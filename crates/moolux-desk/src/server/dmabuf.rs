//! Wayland `zwp_linux_dmabuf_v1` (v3, v4 with a graphics card) support for hardware-accelerated clients.
//!
//! Advertises `DRM_FORMAT_ARGB8888` and `DRM_FORMAT_XRGB8888` with `DRM_FORMAT_MOD_LINEAR`
//! so GPU-rendered clients (Chrome/Chromium, Electron, Firefox) can offload rasterization
//! and video decode to `/dev/dri/renderD128` and share linear DMA-BUF frames with `desk`.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Mutex;

use wayland_protocols::wp::linux_dmabuf::zv1::server::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1},
};
use wayland_server::{
    protocol::wl_buffer::{self, WlBuffer},
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};

use super::State;

pub const DRM_FORMAT_ARGB8888: u32 = 0x3432_5241;
pub const DRM_FORMAT_XRGB8888: u32 = 0x3432_5258;
pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;

const DMA_BUF_IOCTL_SYNC: libc::Ioctl = 0x4008_6200u32 as libc::Ioctl;
const DMA_BUF_SYNC_READ: u64 = 1;
const DMA_BUF_SYNC_END: u64 = 4;

#[derive(Debug)]
struct Plane {
    fd: OwnedFd,
    offset: u32,
    stride: u32,
    modifier: u64,
}

#[derive(Default)]
pub struct Params {
    planes: [Option<Plane>; 4],
    used: bool,
}

/// A linear DMA-BUF backed `wl_buffer`, mapped read-only for compositor blitting.
pub struct DmabufBuffer {
    fd: OwnedFd,
    map: *mut u8,
    map_len: usize,
    offset: usize,
    stride: usize,
    width: i32,
    height: i32,
    format: u32,
    pub alpha: bool,
}

// SAFETY: `map` is a `PROT_READ | MAP_SHARED` mapping owned solely by this `DmabufBuffer`
// and accessed only under `&self` on the compositor thread.
unsafe impl Send for DmabufBuffer {}
unsafe impl Sync for DmabufBuffer {}

impl Drop for DmabufBuffer {
    fn drop(&mut self) {
        if !self.map.is_null() && self.map_len > 0 {
            // SAFETY: `self.map` and `self.map_len` came from a successful `libc::mmap`.
            unsafe { libc::munmap(self.map.cast(), self.map_len) };
        }
    }
}

impl DmabufBuffer {
    fn new(plane: Plane, width: i32, height: i32, format: u32) -> Result<Self, &'static str> {
        if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
            return Err("invalid dmabuf dimensions");
        }
        if plane.modifier != DRM_FORMAT_MOD_LINEAR {
            return Err("only linear dmabuf modifier is supported");
        }
        let alpha = match format {
            DRM_FORMAT_ARGB8888 => true,
            DRM_FORMAT_XRGB8888 => false,
            _ => return Err("unsupported dmabuf pixel format"),
        };
        let min_stride = (width as u32).checked_mul(4).ok_or("stride overflow")?;
        if plane.stride < min_stride {
            return Err("dmabuf stride smaller than width * 4");
        }
        let end = (plane.offset as usize)
            .checked_add((plane.stride as usize).checked_mul(height as usize).ok_or("size overflow")?)
            .ok_or("offset overflow")?;
        // SAFETY: `plane.fd` is a valid open file descriptor.
        let map = unsafe { libc::mmap(std::ptr::null_mut(), end, libc::PROT_READ, libc::MAP_SHARED, plane.fd.as_raw_fd(), 0) };
        if map == libc::MAP_FAILED {
            return Err("mmap failed on dmabuf fd");
        }
        Ok(Self {
            fd: plane.fd,
            map: map.cast(),
            map_len: end,
            offset: plane.offset as usize,
            stride: plane.stride as usize,
            width,
            height,
            format,
            alpha,
        })
    }


    /// Build a fullscreen overlay scanout request for this linear DMA-BUF.
    pub fn scanout_request(&self, crtc_width: u32, crtc_height: u32) -> crate::output::overlay::ScanoutRequest {
        crate::output::overlay::ScanoutRequest {
            width: self.width as u32,
            height: self.height as u32,
            stride: self.stride as u32,
            offset: self.offset as u32,
            fourcc: self.format,
            modifier: DRM_FORMAT_MOD_LINEAR,
            crtc_width,
            crtc_height,
        }
    }

    /// Raw DMA-BUF file descriptor for DRM Prime import when direct scanout is supported.
    pub fn raw_fd(&self) -> std::os::fd::RawFd {
        self.fd.as_raw_fd()
    }

    /// Synchronize CPU cache and copy pixels into `px`, reusing `px`'s allocation when sized identically.
    pub fn copy_into(&self, px: &mut Vec<u32>) -> Option<(i32, i32)> {
        if self.map.is_null() {
            return None;
        }
        let need = (self.width * self.height) as usize;
        if px.len() != need {
            px.resize(need, 0);
        }
        let start = DMA_BUF_SYNC_READ;
        let end = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ;
        // SAFETY: `DMA_BUF_IOCTL_SYNC` takes a `*const u64` flags pointer; non-dmabuf fds simply return ENOTTY.
        unsafe { libc::ioctl(self.fd.as_raw_fd(), DMA_BUF_IOCTL_SYNC, &start) };
        for y in 0..self.height as usize {
            // SAFETY: `self.offset + self.stride * self.height <= self.map_len` was verified in `new()`.
            unsafe {
                let from = self.map.add(self.offset + y * self.stride);
                std::ptr::copy_nonoverlapping(from, px[y * self.width as usize..].as_mut_ptr().cast::<u8>(), self.width as usize * 4);
            }
        }
        // SAFETY: paired end-sync for `DMA_BUF_IOCTL_SYNC`.
        unsafe { libc::ioctl(self.fd.as_raw_fd(), DMA_BUF_IOCTL_SYNC, &end) };
        Some((self.width, self.height))
    }
}

/// The graphics card's render node, as a device number: what clients are told to draw on.
/// Without one (a virtual machine without a GPU) there is nothing to point to.
pub fn render_device() -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri").ok()?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("renderD")).collect();
    nodes.sort_by_key(|e| e.file_name());
    nodes.first().and_then(|e| e.metadata().ok()).map(|m| m.rdev())
}

/// The (format, modifier) pairs of the feedback table: 16 bytes each, as the protocol says.
fn format_table() -> Vec<u8> {
    let mut out = Vec::new();
    for fmt in [DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888] {
        out.extend_from_slice(&fmt.to_ne_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&DRM_FORMAT_MOD_LINEAR.to_ne_bytes());
    }
    out
}

fn table_file(table: &[u8]) -> Option<OwnedFd> {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    // SAFETY: a plain syscall; the descriptor it returns is owned from here on.
    let fd = unsafe { libc::memfd_create(c"moolux-dmabuf-formats".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    // SAFETY: `fd` is a new, valid descriptor that nobody else holds.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(table).ok()?;
    Some(file.into())
}

/// Mesa (and Chromium) learn from this which card to draw on; without it they fall back to
/// drawing with the processor.
fn send_feedback(feedback: &ZwpLinuxDmabufFeedbackV1) {
    let (Some(device), table) = (render_device(), format_table()) else { return };
    let Some(file) = table_file(&table) else { return };
    let device = device.to_ne_bytes().to_vec();
    feedback.format_table(std::os::fd::AsFd::as_fd(&file), table.len() as u32);
    feedback.main_device(device.clone());
    feedback.tranche_target_device(device);
    feedback.tranche_flags(zwp_linux_dmabuf_feedback_v1::TrancheFlags::empty());
    feedback.tranche_formats([0u16, 1u16].iter().flat_map(|i| i.to_ne_bytes()).collect());
    feedback.tranche_done();
    feedback.done();
}

pub fn globals(dh: &DisplayHandle) {
    // Version 4 brings the feedback; it is only of use when there is a card to point to.
    dh.create_global::<State, ZwpLinuxDmabufV1, _>(if render_device().is_some() { 4 } else { 3 }, ());
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &ZwpLinuxDmabufFeedbackV1, _: zwp_linux_dmabuf_feedback_v1::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl GlobalDispatch<ZwpLinuxDmabufV1, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<ZwpLinuxDmabufV1>, _: &(), init: &mut DataInit<'_, Self>) {
        let dmabuf = init.init(new, ());
        for fmt in [DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888] {
            dmabuf.format(fmt);
            if dmabuf.version() >= 3 {
                dmabuf.modifier(fmt, (DRM_FORMAT_MOD_LINEAR >> 32) as u32, DRM_FORMAT_MOD_LINEAR as u32);
            }
        }
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &ZwpLinuxDmabufV1, request: zwp_linux_dmabuf_v1::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            zwp_linux_dmabuf_v1::Request::CreateParams { params_id } => {
                init.init(params_id, Mutex::new(Params::default()));
            }
            zwp_linux_dmabuf_v1::Request::GetDefaultFeedback { id } | zwp_linux_dmabuf_v1::Request::GetSurfaceFeedback { id, .. } => {
                let feedback = init.init(id, ());
                send_feedback(&feedback);
            }
            _ => {}
        }
    }
}

fn take_plane0(params: &Mutex<Params>) -> Result<Plane, &'static str> {
    let mut p = params.lock().map_err(|_| "params lock poisoned")?;
    if p.used {
        return Err("params already used");
    }
    p.used = true;
    p.planes[0].take().ok_or("missing plane 0")
}

impl Dispatch<ZwpLinuxBufferParamsV1, Mutex<Params>> for State {
    fn request(
        _: &mut Self,
        client: &Client,
        params_res: &ZwpLinuxBufferParamsV1,
        request: zwp_linux_buffer_params_v1::Request,
        params: &Mutex<Params>,
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_linux_buffer_params_v1::Request::Add { fd, plane_idx, offset, stride, modifier_hi, modifier_lo } => {
                let Ok(mut p) = params.lock() else { return };
                if p.used {
                    params_res.post_error(zwp_linux_buffer_params_v1::Error::AlreadyUsed, "params already used");
                    return;
                }
                if plane_idx >= 4 {
                    params_res.post_error(zwp_linux_buffer_params_v1::Error::PlaneIdx, "plane_idx >= 4");
                    return;
                }
                if p.planes[plane_idx as usize].is_some() {
                    params_res.post_error(zwp_linux_buffer_params_v1::Error::PlaneSet, "duplicate plane_idx");
                    return;
                }
                let modifier = ((modifier_hi as u64) << 32) | (modifier_lo as u64);
                p.planes[plane_idx as usize] = Some(Plane { fd, offset, stride, modifier });
            }
            zwp_linux_buffer_params_v1::Request::Create { width, height, format, flags: _ } => {
                let buf = take_plane0(params).and_then(|plane| DmabufBuffer::new(plane, width, height, format));
                match buf {
                    Ok(b) => {
                        if let Ok(wl_buf) = client.create_resource::<WlBuffer, DmabufBuffer, State>(dh, 1, b) {
                            params_res.created(&wl_buf);
                        } else {
                            params_res.failed();
                        }
                    }
                    Err(_) => params_res.failed(),
                }
            }
            zwp_linux_buffer_params_v1::Request::CreateImmed { buffer_id, width, height, format, flags: _ } => {
                match take_plane0(params).and_then(|plane| DmabufBuffer::new(plane, width, height, format)) {
                    Ok(b) => {
                        init.init(buffer_id, b);
                    }
                    Err(msg) => {
                        params_res.post_error(zwp_linux_buffer_params_v1::Error::InvalidFormat, msg);
                    }
                }
            }
            zwp_linux_buffer_params_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, DmabufBuffer> for State {
    fn request(_: &mut Self, _: &Client, _: &WlBuffer, _: wl_buffer::Request, _: &DmabufBuffer, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::FromRawFd;

    fn memfd(bytes: &[u8]) -> OwnedFd {
        // SAFETY: `memfd_create` with valid C string and `MFD_CLOEXEC`.
        let fd = unsafe { libc::memfd_create(c"dmabuf-test".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0);
        // SAFETY: `fd` is a newly created owned fd.
        let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
        f.write_all(bytes).unwrap();
        OwnedFd::from(f)
    }

    #[test]
    fn the_format_table_is_pairs_of_sixteen_bytes() {
        let t = format_table();
        assert_eq!(t.len(), 32);
        assert_eq!(u32::from_ne_bytes(t[0..4].try_into().unwrap()), DRM_FORMAT_ARGB8888);
        assert_eq!(u32::from_ne_bytes(t[16..20].try_into().unwrap()), DRM_FORMAT_XRGB8888);
        assert_eq!(u64::from_ne_bytes(t[24..32].try_into().unwrap()), DRM_FORMAT_MOD_LINEAR);
        let file = table_file(&t).unwrap();
        assert_eq!(std::fs::metadata(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap().len(), 32);
    }

    #[test]
    fn linear_dmabuf_copies_pixels_and_rejects_bad_inputs() {
        let pixels: [u32; 4] = [0xff11_2233, 0xff44_5566, 0xff77_8899, 0xffaa_bbcc];
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        let buf = DmabufBuffer::new(
            Plane { fd: memfd(&bytes), offset: 0, stride: 8, modifier: DRM_FORMAT_MOD_LINEAR },
            2,
            2,
            DRM_FORMAT_ARGB8888,
        )
        .unwrap();
        assert!(buf.alpha);
        let mut out = Vec::new();
        assert_eq!(buf.copy_into(&mut out), Some((2, 2)));
        assert_eq!(out, pixels);

        assert!(DmabufBuffer::new(
            Plane { fd: memfd(&bytes), offset: 0, stride: 8, modifier: 1 },
            2,
            2,
            DRM_FORMAT_XRGB8888,
        )
        .is_err());
        assert!(DmabufBuffer::new(
            Plane { fd: memfd(&bytes), offset: 0, stride: 4, modifier: DRM_FORMAT_MOD_LINEAR },
            2,
            2,
            DRM_FORMAT_XRGB8888,
        )
        .is_err());
    }
}
