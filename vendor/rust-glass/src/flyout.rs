//! A small second window without a frame, such as the one above a tray icon. Added for Tonearm, not
//! part of rust-glass upstream.
//!
//! Open it with [`HostCommand::Flyout`](crate::context::HostCommand::Flyout) and draw it in
//! [`App::flyout`]. It closes when another window gets the keyboard.

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::{CursorIcon, Window, WindowId, WindowLevel};

use crate::app::{App, FrameInfo, HostEvent, abandoned_input, modifiers, round_corners, run_ui};
use crate::context::{Context, Cursor, HostCommand, Waker};
use crate::geometry::vec2;
use crate::gpu::{Gpu, Renderer};
use crate::input::{Event, Key};

/// Where a flyout goes and how large it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flyout {
    /// Size in points.
    pub size: (f32, f32),
    /// What it belongs to, such as a tray icon, in pixels of the desktop.
    pub at: (i32, i32),
    /// The monitor without its task bar in pixels: left, top, right, bottom.
    pub area: [i32; 4],
}

impl Flyout {
    /// Left, top, width and height in pixels, and pixels per point. It goes to the end of the
    /// monitor that is nearer to `at`, and gets smaller where there is no room.
    fn place(&self, scale: f32, zoom: f32) -> (i32, i32, u32, u32, f32) {
        let [left, top, right, bottom] = self.area;
        let gap = (12.0 * scale).round() as i32;
        let room = |from: i32, to: i32, points: f32| (to - from - 2 * gap).max(1) as f32 / points;
        let ppp = (scale * zoom).min(room(left, right, self.size.0)).min(room(top, bottom, self.size.1));
        let (w, h) = ((self.size.0 * ppp).round() as i32, (self.size.1 * ppp).round() as i32);
        let x = (self.at.0 - w / 2).min(right - gap - w).max(left + gap);
        let y = if self.at.1 < top + (bottom - top) / 2 { top + gap } else { bottom - gap - h };
        (x, y, w.max(1) as u32, h.max(1) as u32, ppp)
    }
}

/// Lets [`run_ui`] draw the flyout of an app.
struct View<'a>(&'a mut dyn App);

impl App for View<'_> {
    fn update(&mut self, ctx: &mut Context, info: &FrameInfo) {
        self.0.flyout(ctx, info);
    }
}

pub(crate) struct Side {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    corner: f32,
    access: accesskit_winit::Adapter,
    pub ctx: Context,
    events: Vec<Event>,
    cursor: Cursor,
    start: Instant,
    pub redraw: bool,
    wake_at: Option<Instant>,
    pub shown: bool,
    ppp: f32,
}

impl Side {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, format: wgpu::TextureFormat, corner: f32, title: &str, proxy: EventLoopProxy<HostEvent>, waker: Option<Waker>) -> Result<Side, String> {
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_decorations(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_visible(false);
        #[cfg(windows)]
        let attrs = winit::platform::windows::WindowAttributesExtWindows::with_skip_taskbar(attrs, true);
        let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
        let access = accesskit_winit::Adapter::with_event_loop_proxy(el, &window, proxy);
        let surface = gpu.instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&gpu.adapter);
        let mut config = surface.get_default_config(&gpu.adapter, 1, 1).ok_or("the flyout's surface is not supported")?;
        if caps.formats.contains(&format) {
            config.format = format;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 1;
        let corner = round_corners(&window, &caps, &mut config, corner);
        let renderer = Renderer::new(gpu, config.format);
        let mut ctx = Context::new();
        ctx.quality = crate::Quality::Full;
        if let Some(w) = waker {
            ctx.set_waker(w);
        }
        Ok(Side { window, surface, config, renderer, corner, access, ctx, events: Vec::new(), cursor: Cursor::Default, start: Instant::now(), redraw: false, wake_at: None, shown: false, ppp: 1.0 })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn access(&mut self, ev: accesskit_winit::WindowEvent) {
        use accesskit_winit::WindowEvent as W;
        match ev {
            W::InitialTreeRequested => self.ctx.set_accessibility(true),
            W::ActionRequested(req) => {
                if let Some((id, a)) = crate::accessibility::from_accesskit(&req) {
                    self.events.push(Event::Access(id, a));
                }
            }
            W::AccessibilityDeactivated => self.ctx.set_accessibility(false),
        }
        self.redraw = true;
    }

    pub fn show(&mut self, el: &ActiveEventLoop, gpu: &Gpu, app: &mut dyn App, to: &Flyout) {
        let inside = |p: PhysicalPosition<i32>, s: PhysicalSize<u32>| (p.x..p.x + s.width as i32).contains(&to.at.0) && (p.y..p.y + s.height as i32).contains(&to.at.1);
        let scale = el.available_monitors().find(|m| inside(m.position(), m.size())).map_or(self.window.scale_factor(), |m| m.scale_factor());
        let (x, y, w, h, ppp) = to.place(scale as f32, app.zoom());
        self.ppp = ppp;
        // Moving to a monitor with another scale can change the size, and the size the position.
        for _ in 0..2 {
            self.window.set_outer_position(PhysicalPosition::new(x, y));
            let _ = self.window.request_inner_size(PhysicalSize::new(w, h));
        }
        self.shown = true;
        // Drawn first, so the last picture does not flash up.
        self.frame(gpu, app);
        self.window.set_visible(true);
        self.window.focus_window();
        self.redraw = true;
    }

    /// Returns whether it was open.
    pub fn hide(&mut self) -> bool {
        self.window.set_visible(false);
        self.events = abandoned_input();
        self.wake_at = None;
        std::mem::take(&mut self.shown)
    }

    pub fn frame(&mut self, gpu: &Gpu, app: &mut dyn App) {
        self.redraw = false;
        let PhysicalSize { width, height } = self.window.inner_size();
        if !self.shown || width == 0 || height == 0 {
            return;
        }
        if (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&gpu.device, &self.config);
        }
        let stats = self.renderer.poll_stats();
        self.ctx.apply_stats(stats);
        let events = std::mem::take(&mut self.events);
        let size = vec2(width as f32, height as f32) / self.ppp;
        let time = self.start.elapsed().as_secs_f64();
        run_ui(&mut self.ctx, &mut View(app), &FrameInfo::default(), size, self.ppp, time, &events);
        if self.ctx.accessibility() {
            let (ctx, title) = (&self.ctx, self.window.title());
            self.access.update_if_active(|| ctx.access_update(&title));
        }
        for u in self.ctx.uploads.drain(..) {
            self.renderer.upload_image(u);
        }
        for id in self.ctx.removed_images.drain(..) {
            self.renderer.remove_image(id);
        }
        self.renderer.upload_atlas(&mut self.ctx.text);
        use wgpu::CurrentSurfaceTexture as C;
        let frame = match self.surface.get_current_texture() {
            C::Success(t) => t,
            C::Suboptimal(t) => {
                self.config.width = 0;
                t
            }
            _ => {
                self.config.width = 0;
                self.wake_at = Some(Instant::now() + Duration::from_millis(50));
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        self.renderer.corner = self.corner * self.ppp;
        self.renderer.render(&self.ctx.paint.data, &view, width, height);
        self.window.pre_present_notify();
        gpu.queue.present(frame);
        if self.cursor != self.ctx.cursor {
            self.cursor = self.ctx.cursor;
            self.window.set_cursor(if self.cursor == Cursor::Pointer { CursorIcon::Pointer } else { CursorIcon::Default });
        }
        self.redraw = self.ctx.wants_repaint();
        self.wake_at = self.ctx.repaint_deadline().map(|at| self.start + Duration::from_secs_f64(at.max(0.0)));
    }

    /// `key` is the key of a key press.
    pub fn event(&mut self, ev: WindowEvent, key: Option<Key>, gpu: &Gpu, app: &mut dyn App) {
        self.access.process_event(&self.window, &ev);
        if !self.shown {
            // Kept, it would count at the next opening.
            return;
        }
        self.redraw = true;
        match ev {
            WindowEvent::RedrawRequested => self.frame(gpu, app),
            WindowEvent::CloseRequested | WindowEvent::Focused(false) => self.ctx.host_commands.push(HostCommand::Flyout(None)),
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(self.ppp.into());
                self.events.push(Event::PointerMoved(vec2(p.x, p.y)));
            }
            WindowEvent::CursorLeft { .. } => self.events.push(Event::PointerLeft),
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                self.events.push(if state == ElementState::Pressed { Event::PointerDown } else { Event::PointerUp });
            }
            WindowEvent::MouseWheel { delta, .. } => self.events.push(Event::Scroll(match delta {
                MouseScrollDelta::LineDelta(x, y) => vec2(x, y) * 56.0,
                MouseScrollDelta::PixelDelta(p) => vec2(p.x as f32, p.y as f32) / self.ppp,
            })),
            WindowEvent::ModifiersChanged(m) => self.events.push(Event::Modifiers(modifiers(m.state()))),
            WindowEvent::KeyboardInput { .. } => self.events.extend(key.map(Event::Key)),
            WindowEvent::Focused(true) => self.events.push(Event::Focus(true)),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Occluded(false) => {}
            _ => self.redraw = false,
        }
    }

    /// Asks for the next frame, or wakes the loop in time for it.
    pub fn pace(&mut self, el: &ActiveEventLoop) {
        if !self.shown {
            return;
        }
        if self.wake_at.is_some_and(|at| at <= Instant::now()) {
            self.wake_at = None;
            self.redraw = true;
        }
        if self.redraw {
            self.window.request_redraw();
        } else if let Some(at) = self.wake_at {
            el.set_control_flow(match el.control_flow() {
                ControlFlow::Wait => ControlFlow::WaitUntil(at),
                ControlFlow::WaitUntil(t) => ControlFlow::WaitUntil(t.min(at)),
                ControlFlow::Poll => ControlFlow::Poll,
            });
        }
    }
}

#[test]
fn a_flyout_stays_on_its_monitor() {
    let at = |x, y| Flyout { size: (340.0, 500.0), at: (x, y), area: [0, 0, 1920, 1032] };
    assert_eq!(at(1700, 1050).place(1.0, 1.0), (1530, 520, 340, 500, 1.0));
    assert_eq!(at(1910, 900).place(1.0, 1.0).0, 1920 - 12 - 340, "in the right corner");
    assert_eq!(at(5, 1050).place(1.0, 1.0).0, 12);
    assert_eq!(at(1700, 10).place(1.0, 1.0).1, 12, "a task bar at the top");
    let (_, y, w, h, ppp) = at(1700, 1050).place(1.5, 1.6);
    assert!(y >= 0 && h <= 1032 - 36 && w < 816 && ppp < 2.4, "too large for the monitor");
    let left = Flyout { size: (340.0, 500.0), at: (-300, 1050), area: [-1920, 0, 0, 1032] };
    assert_eq!(left.place(1.0, 1.0).0, -352, "on a monitor to the left");
}
