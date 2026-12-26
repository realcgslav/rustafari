//! Films straight to the screen on Wayland.
//!
//! A film with nothing above it doesn't have to be painted. The compositor gets the memory that the decoder wrote, still in planes of
//! brightness and colour, and makes pixels of it on the graphics card, together with everything else on the screen. The film lies on
//! a surface of its own above the window's, and what lies on the film has small surfaces above that. All of them change in the same
//! frame of the screen.

#[cfg(target_os = "linux")]
pub use wayland::Plane;

use rf_engine::{Rect, Shown, Still};
use std::sync::Arc;

/// The film, its place in the window in pixels, what lies on it, and how far down in the window the frame begins.
type Film<'a> = Option<(&'a Arc<Still>, Rect, &'a Shown, usize)>;

#[cfg(target_os = "linux")]
mod wayland {
    use super::{Film, Rect};
    use rf_engine::{Lid, Patch};
    use rf_media::{
        decoder::memory,
        picture::{Lent, Picture},
    };
    use std::{
        fs::File,
        io::Write,
        os::fd::AsFd,
        sync::{Arc, Mutex},
    };
    use wayland_client::{
        Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
        backend::{Backend, ObjectId},
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_buffer::{self, WlBuffer},
            wl_compositor::WlCompositor,
            wl_registry::{self, WlRegistry},
            wl_shm::{self, WlShm},
            wl_shm_pool::WlShmPool,
            wl_subcompositor::WlSubcompositor,
            wl_subsurface::WlSubsurface,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::wp::{
        color_representation::v1::client::{
            wp_color_representation_manager_v1::{self, WpColorRepresentationManagerV1},
            wp_color_representation_surface_v1::{ChromaLocation, Coefficients, Range, WpColorRepresentationSurfaceV1},
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    };
    use winit::{
        raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle},
        window::Window,
    };

    /// What the compositor has told us.
    #[derive(Default)]
    struct Told {
        /// What it can read, and with which colours.
        formats: Vec<wl_shm::Format>,
        colours: Vec<(Coefficients, Range)>,
    }

    /// The film's own surface.
    pub struct Plane {
        /// The parts below live on this connection, which is the window's.
        queue: EventQueue<Told>,
        told: Told,
        shm: WlShm,
        surface: WlSurface,
        place: WlSubsurface,
        view: WpViewport,
        /// What its colours are, and whether they are dense. Where samples lie may be said only of the others, and cannot be taken back.
        colours: (bool, WpColorRepresentationSurfaceV1),
        manager: WpColorRepresentationManagerV1,
        /// The decoder's memory as the compositor knows it.
        pool: Option<(Arc<File>, WlShmPool)>,
        /// The picture on the screen, by its address, where it is, and which part of it.
        shown: Option<(usize, Rect, Rect)>,
        lids: Vec<Cover>,
        /// What makes more of them.
        compositor: WlCompositor,
        places: WlSubcompositor,
        views: WpViewporter,
        parent: WlSurface,
    }

    /// The surface of one thing that lies on the film.
    struct Cover {
        surface: WlSurface,
        place: WlSubsurface,
        view: WpViewport,
        shown: Option<(Patch, Arc<Vec<u32>>)>,
    }

    impl Drop for Cover {
        fn drop(&mut self) {
            self.view.destroy();
            self.place.destroy();
            self.surface.destroy();
        }
    }

    impl Plane {
        /// `None` when the system shows no planes, or would guess their colours. Then the window paints films itself.
        pub fn new(window: &Window) -> Option<Plane> {
            let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else { return None };
            let RawWindowHandle::Wayland(own) = window.window_handle().ok()?.as_raw() else { return None };
            // SAFETY: the window keeps its connection open, and whoever has a `Plane` drops it before the window.
            let connection = Connection::from_backend(unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) });
            // SAFETY: this is the live surface of that window, on the same connection.
            let parent = unsafe { ObjectId::from_ptr(WlSurface::interface(), own.surface.as_ptr().cast()) }.ok()?;
            let parent = WlSurface::from_id(&connection, parent).ok()?;
            let (globals, mut queue) = registry_queue_init::<Told>(&connection).ok()?;
            let q = queue.handle();
            let shm: WlShm = globals.bind(&q, 1..=1, ()).ok()?;
            let manager: WpColorRepresentationManagerV1 = globals.bind(&q, 1..=1, ()).ok()?;
            let views: WpViewporter = globals.bind(&q, 1..=1, ()).ok()?;
            let compositor: WlCompositor = globals.bind(&q, 4..=6, ()).ok()?;
            let places: WlSubcompositor = globals.bind(&q, 1..=1, ()).ok()?;
            let mut told = Told::default();
            queue.roundtrip(&mut told).ok()?;
            let known = |m| [Range::Limited, Range::Full].iter().all(|r| told.colours.contains(&(m, *r)));
            let planar = [wl_shm::Format::Yuv420, wl_shm::Format::Yuv444].iter().all(|f| told.formats.contains(f));
            if !planar || ![Coefficients::Bt601, Coefficients::Bt709, Coefficients::Bt2020].into_iter().all(known) {
                manager.destroy();
                return None;
            }
            let (surface, place, view) = over(&compositor, &places, &views, &parent, &q);
            let colours = (true, manager.get_surface(&surface, &q, ()));
            Some(Plane { queue, told, shm, surface, place, view, colours, manager, pool: None, shown: None, lids: vec![], compositor, places, views, parent })
        }

        /// Gives back the pictures that the compositor has read.
        pub fn settle(&mut self) {
            _ = self.queue.dispatch_pending(&mut self.told);
            // The decoder has gone, and its memory should go too.
            if let Some((_, pool)) = self.pool.take_if(|p| Arc::strong_count(&p.0) == 1) {
                pool.destroy();
            }
        }

        /// What the next frame of the window shows. `k` is how many pixels a unit of the window has.
        pub fn show(&mut self, film: Film, k: f32) {
            self.settle();
            let q = self.queue.handle();
            let picture = film.and_then(|(still, at, shown, top)| Some((still.source()?.downcast::<Picture>().ok()?, at, shown, top)));
            let Some((picture, at, shown, top)) = picture else {
                self.lids.clear();
                if self.shown.take().is_some() {
                    self.surface.attach(None, 0, 0);
                    self.surface.commit();
                }
                return;
            };
            let Some(p) = picture.lent().cloned() else { return };
            let now = (Arc::as_ptr(&picture) as usize, at, shown.part);
            let old = self.shown.replace(now);
            if old != Some(now) {
                self.place.set_position((at.x0 / k) as i32, (at.y0 / k) as i32);
                self.view.set_destination((at.w() / k) as i32, (at.h() / k) as i32);
                let ((w, h), part) = (p.planar.size, shown.part);
                // In the protocol's steps, and never past the picture, which would be an error. The size is one step smaller than the
                // place: where both are the same, some compositors smooth nothing, not even colour, which has half the samples.
                let step = |v: f32, all: u32| (v as f64 * all as f64 * 256.0).floor();
                let less = |v: f32, all: u32| (step(v, all) - 1.0).max(1.0) / 256.0;
                self.view.set_source(step(part.x0, w) / 256.0, step(part.y0, h) / 256.0, less(part.x1 - part.x0, w), less(part.y1 - part.y0, h));
                if old.is_none_or(|o| o.0 != now.0) {
                    self.attach(&p, picture, &q);
                }
                self.surface.commit();
            }
            self.cover(&shown.lids, top, k, &q);
        }

        /// Puts the lids over the film.
        fn cover(&mut self, lids: &[Lid], top: usize, k: f32, q: &QueueHandle<Told>) {
            self.lids.truncate(lids.len());
            while self.lids.len() < lids.len() {
                let (surface, place, view) = over(&self.compositor, &self.places, &self.views, &self.parent, q);
                self.lids.push(Cover { surface, place, view, shown: None });
            }
            for (c, l) in self.lids.iter_mut().zip(lids) {
                let [x, y, w, h] = l.place;
                let at = [x, y + top, w, h];
                if c.shown.as_ref().is_some_and(|s| s.0 == at && Arc::ptr_eq(&s.1, &l.px)) {
                    continue;
                }
                let unit = |v: usize| (v as f32 / k) as i32;
                c.place.set_position(unit(x), unit(y + top));
                c.view.set_destination(unit(w), unit(h));
                if !c.shown.as_ref().is_some_and(|s| Arc::ptr_eq(&s.1, &l.px)) {
                    let Ok(file) = pixels(&l.px) else { continue };
                    let (w, h) = (w as i32, h as i32);
                    let pool = self.shm.create_pool(file.as_fd(), w * h * 4, q, ());
                    // The memory lives until the compositor has read it.
                    let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, q, Mutex::new(None));
                    pool.destroy();
                    c.surface.attach(Some(&buffer), 0, 0);
                    c.surface.damage_buffer(0, 0, w, h);
                }
                c.surface.commit();
                c.shown = Some((at, l.px.clone()));
            }
        }

        fn attach(&mut self, p: &Lent, picture: Arc<Picture>, q: &QueueHandle<Told>) {
            if !self.pool.as_ref().is_some_and(|o| Arc::ptr_eq(&o.0, &p.file))
                && let Some((_, old)) = self.pool.replace((p.file.clone(), self.shm.create_pool(p.file.as_fd(), Lent::FILE as i32, q, ())))
            {
                old.destroy();
            }
            let Some((_, pool)) = &self.pool else { return };
            // The planes have even sides, and the last column or row may be a copy that isn't shown.
            let (w, h) = p.planar.sides()[0];
            let (w, h) = (w as i32, h as i32);
            let format = if p.planar.dense { wl_shm::Format::Yuv444 } else { wl_shm::Format::Yuv420 };
            let buffer = pool.create_buffer(p.at as i32, w, h, w, format, q, Mutex::new(Some(picture)));
            // The numbers of ITU-T H.273.
            let matrix = match p.planar.colours.matrix {
                1 => Coefficients::Bt709,
                9 => Coefficients::Bt2020,
                _ => Coefficients::Bt601,
            };
            if self.colours.0 != p.planar.dense {
                self.colours.1.destroy();
                self.colours = (p.planar.dense, self.manager.get_surface(&self.surface, q, ()));
                if !p.planar.dense {
                    self.colours.1.set_chroma_location(ChromaLocation::Type1);
                }
            }
            self.colours.1.set_coefficients_and_range(matrix, if p.planar.colours.full { Range::Full } else { Range::Limited });
            self.surface.attach(Some(&buffer), 0, 0);
            self.surface.damage_buffer(0, 0, w, h);
        }
    }

    /// A new surface above the window's and all that are there already.
    fn over(compositor: &WlCompositor, places: &WlSubcompositor, views: &WpViewporter, parent: &WlSurface, q: &QueueHandle<Told>) -> (WlSurface, WlSubsurface, WpViewport) {
        let surface = compositor.create_surface(q, ());
        // The mouse belongs to the window.
        let nothing = compositor.create_region(q, ());
        surface.set_input_region(Some(&nothing));
        nothing.destroy();
        let place = places.get_subsurface(&surface, parent, q, ());
        let view = views.get_viewport(&surface, q, ());
        (surface, place, view)
    }

    /// A file in memory with these pixels.
    fn pixels(px: &[u32]) -> std::io::Result<File> {
        let mut file = memory()?;
        file.write_all(&px.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<u8>>())?;
        Ok(file)
    }

    impl Drop for Plane {
        fn drop(&mut self) {
            self.lids.clear();
            self.colours.1.destroy();
            self.manager.destroy();
            self.view.destroy();
            self.place.destroy();
            self.surface.destroy();
            self.pool.iter().for_each(|p| p.1.destroy());
            _ = self.queue.flush();
        }
    }

    /// The picture stays lent until the compositor has read it.
    type Held = Mutex<Option<Arc<Picture>>>;

    impl Dispatch<WlBuffer, Held> for Told {
        fn event(_: &mut Told, buffer: &WlBuffer, event: wl_buffer::Event, held: &Held, _: &Connection, _: &QueueHandle<Told>) {
            if let wl_buffer::Event::Release = event {
                buffer.destroy();
                held.lock().unwrap().take();
            }
        }
    }

    impl Dispatch<WlShm, ()> for Told {
        fn event(told: &mut Told, _: &WlShm, event: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Told>) {
            if let wl_shm::Event::Format { format: WEnum::Value(f) } = event {
                told.formats.push(f);
            }
        }
    }

    impl Dispatch<WpColorRepresentationManagerV1, ()> for Told {
        fn event(told: &mut Told, _: &WpColorRepresentationManagerV1, event: wp_color_representation_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Told>) {
            if let wp_color_representation_manager_v1::Event::SupportedCoefficientsAndRanges { coefficients: WEnum::Value(c), range: WEnum::Value(r) } = event {
                told.colours.push((c, r));
            }
        }
    }

    impl Dispatch<WlRegistry, GlobalListContents> for Told {
        fn event(_: &mut Told, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Told>) {}
    }

    /// These have nothing to say that matters here.
    macro_rules! silent {
        ($($kind:ty),*) => {
            $(impl Dispatch<$kind, ()> for Told {
                fn event(_: &mut Told, _: &$kind, _: <$kind as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Told>) {}
            })*
        };
    }

    silent!(WlCompositor, WlSubcompositor, WlSubsurface, WlSurface, WlShmPool, wayland_client::protocol::wl_region::WlRegion, WpViewporter, WpViewport, WpColorRepresentationSurfaceV1);
}

/// Other systems paint films in the window.
#[cfg(not(target_os = "linux"))]
pub struct Plane;

#[cfg(not(target_os = "linux"))]
impl Plane {
    pub fn new(_: &winit::window::Window) -> Option<Plane> {
        None
    }

    pub fn settle(&mut self) {}

    pub fn show(&mut self, _: Film, _: f32) {}
}
