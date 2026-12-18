//! DRM hardware overlay plane probing and direct scanout helpers for Q-86.
//!
//! Used to offload fullscreen video / browser / Meet DMA-BUF frames onto a
//! dedicated hardware overlay plane when the display controller exposes one.
//! Drivers without overlay planes (e.g., QEMU/virtio dumb-buffer setups) fall
//! back transparently to the compositor's software blit path.

use drm::control::{crtc, plane, Device as ControlDevice, PlaneType};
use drm::Device;

/// Capabilities discovered for a candidate DRM overlay plane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayInfo {
    pub plane: plane::Handle,
    pub formats: Vec<u32>,
}

impl OverlayInfo {
    /// Return true when the plane advertises support for `fourcc`.
    pub fn supports_format(&self, fourcc: u32) -> bool {
        self.formats.contains(&fourcc)
    }
}

/// Parameters required to validate a fullscreen direct-scanout candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanoutRequest {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub offset: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub crtc_width: u32,
    pub crtc_height: u32,
}

/// Validate whether a linear DMA-BUF frame can be presented via direct overlay scanout.
pub fn can_scanout_fullscreen(req: &ScanoutRequest, info: &OverlayInfo) -> Result<(), &'static str> {
    if req.modifier != 0 {
        return Err("only linear modifier is eligible for direct overlay scanout");
    }
    if !info.supports_format(req.fourcc) {
        return Err("overlay plane does not support buffer fourcc");
    }
    if req.width == 0 || req.height == 0 {
        return Err("invalid zero-sized buffer");
    }
    if req.width != req.crtc_width || req.height != req.crtc_height {
        return Err("buffer dimensions do not match fullscreen crtc mode");
    }
    let min_stride = req.width.checked_mul(4).ok_or("stride overflow")?;
    if req.stride < min_stride {
        return Err("buffer stride smaller than width * 4");
    }
    if req.offset % 4 != 0 {
        return Err("buffer offset is not 4-byte aligned");
    }
    Ok(())
}

/// Probe the DRM card for an overlay plane compatible with `target_crtc`.
/// Returns `None` if the card has no overlay plane or refuses plane queries.
pub fn find_overlay_plane<C: Device + ControlDevice>(
    card: &C,
    target_crtc: crtc::Handle,
) -> Option<OverlayInfo> {
    let res = card.resource_handles().ok()?;
    let planes = card.plane_handles().ok()?;

    for handle in planes {
        let Ok(info) = card.get_plane(handle) else {
            continue;
        };
        if !res.filter_crtcs(info.possible_crtcs()).contains(&target_crtc) {
            continue;
        }
        let Ok(props) = card.get_properties(handle) else {
            continue;
        };
        let is_overlay = props.iter().any(|(prop_handle, value)| {
            card.get_property(*prop_handle)
                .ok()
                .is_some_and(|p| p.name().to_str() == Ok("type") && *value == PlaneType::Overlay as u64)
        });
        if is_overlay {
            return Some(OverlayInfo {
                plane: handle,
                formats: info.formats().to_vec(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const XRGB8888: u32 = 0x3432_5258;
    const ARGB8888: u32 = 0x3432_5241;

    fn sample_info() -> OverlayInfo {
        OverlayInfo {
            plane: unsafe { std::mem::transmute::<u32, plane::Handle>(42u32) },
            formats: vec![XRGB8888, ARGB8888],
        }
    }

    #[test]
    fn accepts_matching_fullscreen_linear_dmabuf() {
        let info = sample_info();
        let req = ScanoutRequest {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            offset: 0,
            fourcc: XRGB8888,
            modifier: 0,
            crtc_width: 1920,
            crtc_height: 1080,
        };
        assert_eq!(can_scanout_fullscreen(&req, &info), Ok(()));
    }

    #[test]
    fn rejects_non_linear_wrong_size_or_bad_format() {
        let info = sample_info();
        let base = ScanoutRequest {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            offset: 0,
            fourcc: XRGB8888,
            modifier: 0,
            crtc_width: 1920,
            crtc_height: 1080,
        };

        assert!(can_scanout_fullscreen(&ScanoutRequest { modifier: 1, ..base }, &info).is_err());
        assert!(can_scanout_fullscreen(&ScanoutRequest { width: 1280, ..base }, &info).is_err());
        assert!(can_scanout_fullscreen(&ScanoutRequest { fourcc: 0x3030_3030, ..base }, &info).is_err());
        assert!(can_scanout_fullscreen(&ScanoutRequest { stride: 100, ..base }, &info).is_err());
        assert!(can_scanout_fullscreen(&ScanoutRequest { offset: 2, ..base }, &info).is_err());
    }
}
