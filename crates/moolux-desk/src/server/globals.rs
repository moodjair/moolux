//! The Wayland globals and core objects the compositor serves.

use super::*;

impl GlobalDispatch<wl_shm::WlShm, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<wl_shm::WlShm>, _: &(), init: &mut DataInit<'_, Self>) {
        let shm = init.init(new, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl GlobalDispatch<wl_output::WlOutput, ()> for State {
    fn bind(state: &mut Self, _: &DisplayHandle, _: &Client, new: New<wl_output::WlOutput>, _: &(), init: &mut DataInit<'_, Self>) {
        let o = init.init(new, ());
        let (w, h) = state.screen;
        o.geometry(0, 0, 0, 0, wl_output::Subpixel::Unknown, "MooLux".into(), "screen".into(), wl_output::Transform::Normal);
        o.mode(wl_output::Mode::Current | wl_output::Mode::Preferred, w, h, 60000);
        if o.version() >= 2 {
            o.scale(1);
            o.done();
        }
    }
}

impl GlobalDispatch<wl_seat::WlSeat, ()> for State {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<wl_seat::WlSeat>, _: &(), init: &mut DataInit<'_, Self>) {
        let seat = init.init(new, ());
        seat.capabilities(wl_seat::Capability::Pointer | wl_seat::Capability::Keyboard | wl_seat::Capability::Touch);
    }
}

/// Requests that need no action.
macro_rules! ignore {
    ($($interface:ty),*) => {$(
        impl Dispatch<$interface, ()> for State {
            fn request(_: &mut Self, _: &Client, _: &$interface, _: <$interface as Resource>::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
        }
    )*};
}
ignore!(wl_region::WlRegion, wl_output::WlOutput, wl_keyboard::WlKeyboard);

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_callback::WlCallback, _: wl_callback::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn request(_state: &mut Self, _: &Client, _: &wl_compositor::WlCompositor, request: wl_compositor::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                let s = init.init(id, SurfaceData::default());
                _state.ext.surfaces.push(s);
            }
            wl_compositor::Request::CreateRegion { id } => {
                init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, SurfaceData> for State {
    fn request(state: &mut Self, _: &Client, surface: &wl_surface::WlSurface, request: wl_surface::Request, data: &SurfaceData, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        let Ok(mut pending) = data.pending.lock() else { return };
        match request {
            wl_surface::Request::Attach { buffer, .. } => pending.buffer = Some(buffer),
            wl_surface::Request::Damage { x, y, width, height }
            | wl_surface::Request::DamageBuffer { x, y, width, height } => {
                if width > 0 && height > 0 {
                    let r = ui::Rect { x, y, w: width, h: height };
                    pending.damage = Some(crate::output::joined(pending.damage, r));
                }
            }
            wl_surface::Request::Frame { callback } => pending.frames.push(init.init(callback, ())),
            wl_surface::Request::Commit => {
                let attached = pending.buffer.take();
                let surf_damage = pending.damage.take();
                drop(pending);
                let prev_size = Self::size_of(surface);
                let mut resized = false;
                if let Some(buffer) = attached {
                    // Capture a dup'd DMA-BUF fd for fullscreen direct overlay scanout (Q-114).
                    let is_full = state.has_overlay
                        && state.fullscreen().is_some_and(|i| &state.windows[i].surface == surface);
                    let scanout = if is_full {
                        buffer.as_ref().and_then(|b| b.data::<dmabuf::DmabufBuffer>()).and_then(|d| {
                            // SAFETY: duplicating a valid open DMA-BUF fd with CLOEXEC.
                            let dup = unsafe { libc::fcntl(d.raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
                            if dup >= 0 {
                                use std::os::fd::FromRawFd;
                                // SAFETY: `dup` is a freshly duplicated owned descriptor.
                                let owned = unsafe { OwnedFd::from_raw_fd(dup) };
                                Some((owned, d.scanout_request(state.screen.0 as u32, state.screen.1 as u32)))
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    };
                    if let Ok(mut s) = data.scanout.lock() {
                        *s = scanout;
                    }
                    let mut reusable = data.image.lock().map(|mut i| std::mem::take(&mut i.2)).unwrap_or_default();
                    let image = buffer
                        .as_ref()
                        .and_then(|b| copy_buffer_into(b, &mut reusable).map(|(w, h)| (w, h, reusable)))
                        .unwrap_or_default();
                    // A window with no picture is not shown at all: say why it went.
                    if let (0, Some(b)) = (image.0, buffer.as_ref().and_then(|b| b.data::<BufferData>())) {
                        let have = b.pool.map.lock().map_or(0, |m| if m.0.is_null() { 0 } else { m.1 });
                        eprintln!(
                            "desk: unusable buffer {}x{} stride {} offset {}: mapped {} bytes, file {} bytes",
                            b.width, b.height, b.stride, b.offset, have, Pool::real_size(&b.pool.fd)
                        );
                    }
                    let alpha = buffer.as_ref().is_some_and(|b| {
                        b.data::<BufferData>().is_some_and(|d| d.alpha)
                            || b.data::<dmabuf::DmabufBuffer>().is_some_and(|d| d.alpha)
                    });
                    data.alpha.store(alpha, std::sync::atomic::Ordering::Relaxed);
                    let first = prev_size.0 == 0 && image.0 > 0;
                    resized = (image.0, image.1) != prev_size;
                    if let Ok(mut i) = data.image.lock() {
                        *i = image;
                    }
                    if let Some(b) = buffer {
                        b.release();
                    }
                    if first {
                        if let Some(i) = state.windows.iter().position(|w| &w.surface == surface) {
                            // It shows up where the user is now, even if they switched
                            // while it was starting.
                            state.windows[i].desk = state.ext.desks.current;
                            state.fit_new(i);
                            state.raise(i);
                        }
                    }
                }
                // Propagate explicit surface damage into desktop coordinates (Q-120).
                if !resized {
                    if let (Some(d), Some(win)) = (surf_damage, state.windows.iter().find(|w| &w.surface == surface && !w.minimized && w.desk == state.ext.desks.current)) {
                        let (ox, oy) = if win.full.is_some() { (0, 0) } else { (win.x, win.y) };
                        let mapped = ui::Rect { x: d.x.saturating_add(ox), y: d.y.saturating_add(oy), w: d.w, h: d.h };
                        state.commit_damage = Some(crate::output::joined(state.commit_damage, mapped));
                    } else {
                        state.commit_full = true;
                    }
                } else {
                    state.commit_full = true;
                }
            }
            _ => {}
        }
    }
}

/// Copy the pixels of a client's buffer (`wl_shm` or `dmabuf`) into `px` (reusing its allocation
/// when the size matches), or return `None` if its description does not fit its file.
pub(super) fn copy_buffer_into(buffer: &wl_buffer::WlBuffer, px: &mut Vec<u32>) -> Option<(i32, i32)> {
    if let Some(d) = buffer.data::<dmabuf::DmabufBuffer>() {
        return d.copy_into(px);
    }
    let b = buffer.data::<BufferData>()?;
    let map = b.pool.map.lock().ok()?;
    let (w, h) = (b.width, b.height);
    if map.0.is_null() || w <= 0 || h <= 0 || w > 8192 || h > 8192 || b.offset < 0 || b.stride < w.checked_mul(4)? {
        return None;
    }
    let end = b.offset as usize + b.stride as usize * h as usize;
    if end > map.1 || end > Pool::real_size(&b.pool.fd) {
        return None;
    }
    let need = (w * h) as usize;
    if px.len() != need {
        px.resize(need, 0);
    }
    for y in 0..h as usize {
        // SAFETY: inside the mapping and inside the file, checked above.
        unsafe {
            let from = map.0.add(b.offset as usize + y * b.stride as usize);
            std::ptr::copy_nonoverlapping(from, px[y * w as usize..].as_mut_ptr().cast::<u8>(), w as usize * 4);
        }
    }
    Some((w, h))
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn request(_: &mut Self, _: &Client, shm: &wl_shm::WlShm, request: wl_shm::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let wl_shm::Request::CreatePool { id, fd, size } = request {
            let size = size.max(0) as usize;
            let map = Pool::map(&fd, size);
            if map.is_null() {
                shm.post_error(wl_shm::Error::InvalidFd, "cannot map the pool");
            }
            init.init(id, Arc::new(Pool { fd, map: Mutex::new((map, size)) }));
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Arc<Pool>> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_shm_pool::WlShmPool, request: wl_shm_pool::Request, pool: &Arc<Pool>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            wl_shm_pool::Request::CreateBuffer { id, offset, width, height, stride, format } => {
                let alpha = matches!(format, wayland_server::WEnum::Value(wl_shm::Format::Argb8888));
                init.init(id, BufferData { pool: pool.clone(), offset, width, height, stride, alpha });
            }
            wl_shm_pool::Request::Resize { size } => {
                let Ok(mut m) = pool.map.lock() else { return };
                let size = size.max(0) as usize;
                if size > m.1 {
                    if !m.0.is_null() {
                        // SAFETY: the old mapping, replaced below.
                        unsafe { libc::munmap(m.0.cast(), m.1) };
                    }
                    *m = (Pool::map(&pool.fd, size), size);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufferData> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_buffer::WlBuffer, _: wl_buffer::Request, _: &BufferData, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn request(state: &mut Self, _: &Client, _: &wl_seat::WlSeat, request: wl_seat::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            wl_seat::Request::GetPointer { id } => state.pointers.push(init.init(id, ())),
            wl_seat::Request::GetTouch { id } => state.touches.push(init.init(id, ())),
            wl_seat::Request::GetKeyboard { id } => {
                let k = init.init(id, ());
                if let Ok(fd) = keymap_file() {
                    k.keymap(wl_keyboard::KeymapFormat::XkbV1, fd.as_fd(), KEYMAP.len() as u32 + 1);
                }
                if k.version() >= 4 {
                    k.repeat_info(30, 400);
                }
                state.keyboards.push(k);
            }
            _ => {}
        }
    }
}

pub(super) fn keymap_file() -> std::io::Result<std::fs::File> {
    // SAFETY: a new anonymous file owned by the returned File.
    let fd = unsafe { libc::memfd_create(c"keymap".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut f = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    f.write_all(KEYMAP.as_bytes())?;
    f.write_all(&[0])?;
    Ok(f)
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &xdg_wm_base::XdgWmBase, request: xdg_wm_base::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                let xdg = init.init(id, surface.clone());
                if let Some(Ok(mut x)) = surface.data::<SurfaceData>().map(|d| d.xdg.lock()) {
                    *x = Some(xdg);
                }
            }
            xdg_wm_base::Request::CreatePositioner { id } => {
                init.init(id, Mutex::new(proto::Positioner::default()));
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, wl_surface::WlSurface> for State {
    fn request(state: &mut Self, _: &Client, xdg: &xdg_surface::XdgSurface, request: xdg_surface::Request, surface: &wl_surface::WlSurface, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            xdg_surface::Request::GetToplevel { id } => {
                let toplevel = init.init(id, ());
                let step = state.next_place % 8;
                state.next_place += 1;
                // Size 0x0: the client chooses its own.
                toplevel.configure(0, 0, Vec::new());
                xdg.configure(state.serial());
                state.windows.push(Window { toplevel, xdg: xdg.clone(), surface: surface.clone(), title: "Window".into(), x: 60 + step * 32, y: 60 + step * 28, minimized: false, restore: None, full: None, fixed: false, desk: state.ext.desks.current, parent: None, app_id: String::new() });
            }
            xdg_surface::Request::GetPopup { id, parent, positioner } => {
                state.get_popup(xdg, surface, id, parent, &positioner, init);
            }
            xdg_surface::Request::SetWindowGeometry { x, y, width, height } => {
                state.window_geometry(surface, (x, y, width, height));
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn request(state: &mut Self, client: &Client, toplevel: &xdg_toplevel::XdgToplevel, request: xdg_toplevel::Request, _: &(), dh: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        match request {
            xdg_toplevel::Request::SetTitle { title } => {
                if let Some(w) = state.windows.iter_mut().find(|w| &w.toplevel == toplevel) {
                    let environ = client.get_credentials(dh).ok().and_then(|c| std::fs::read(format!("/proc/{}/environ", c.pid)).ok()).unwrap_or_default();
                    w.title = x11_title(title, &environ);
                    state.dirty = true;
                }
            }
            xdg_toplevel::Request::SetParent { parent } => {
                if let Some(w) = state.windows.iter_mut().find(|w| &w.toplevel == toplevel) {
                    w.parent = parent.filter(|p| p != toplevel);
                    state.dirty = true;
                }
            }
            xdg_toplevel::Request::SetAppId { app_id } => {
                if let Some(w) = state.windows.iter_mut().find(|w| &w.toplevel == toplevel) {
                    w.app_id = app_id.chars().take(100).collect();
                    state.dirty = true;
                }
            }
            xdg_toplevel::Request::Move { .. } => state.client_move(toplevel, None),
            xdg_toplevel::Request::Resize { edges, .. } => state.client_move(toplevel, Some(u32::from(edges) as u8 & 15)),
            xdg_toplevel::Request::SetFullscreen { .. } | xdg_toplevel::Request::UnsetFullscreen => {
                let on = matches!(request, xdg_toplevel::Request::SetFullscreen { .. });
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    state.set_fullscreen(i, on);
                }
            }
            xdg_toplevel::Request::SetMaximized => {
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    // Asking for what it already is changes nothing (it would be undone).
                    if state.windows[i].restore.is_none() {
                        state.toggle_maximized(i);
                    }
                }
            }
            xdg_toplevel::Request::UnsetMaximized => {
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    if state.windows[i].restore.is_some() {
                        state.toggle_maximized(i);
                    }
                }
            }
            xdg_toplevel::Request::SetMinimized => {
                if let Some(i) = state.windows.iter().position(|w| &w.toplevel == toplevel) {
                    state.minimize(i);
                }
            }
            // A largest size means the window is not to be resized.
            xdg_toplevel::Request::SetMaxSize { width, .. } => {
                if let Some(w) = state.windows.iter_mut().find(|w| &w.toplevel == toplevel) {
                    w.fixed = width > 0;
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, toplevel: &xdg_toplevel::XdgToplevel, _: &()) {
        state.windows.retain(|w| &w.toplevel != toplevel);
        let current = state.ext.desks.current;
        let next = state.windows.iter().rev().find(|w| !w.minimized && w.desk == current).map(|w| w.surface.clone());
        if state.focus.as_ref().is_some_and(|f| !state.windows.iter().any(|w| &w.surface == f)) {
            state.focus = None;
            state.focus_on(next);
        }
        state.overview_check();
        state.drag = None;
        state.resize = None;
        state.held = false;
        state.dirty = true;
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for State {
    fn request(_: &mut Self, _: &Client, _: &wl_touch::WlTouch, _: wl_touch::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}
