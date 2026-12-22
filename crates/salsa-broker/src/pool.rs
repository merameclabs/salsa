//! The surfaces: fixed classes, a free list per class, and zeroing whenever a
//! surface is reassigned.
//!
//! A started rung takes a surface of the first class that holds its coded picture in its
//! orientation, padded up to the backend's minimum sides. A surface is the picture in NVENC's
//! ABGR layout (`salsa frame`'s RGBA bytes), class width × 4 bytes a row. A surface a rung lets go
//! goes back to its class's free list, which keeps at most [`FREE_PER_CLASS`]; more are freed.
//! Every surface taken from a free list is zeroed before its first use, whoever had it before, and
//! counted in [`PoolStats::zeroed`]; a new one is allocated zeroed.

use std::sync::Mutex;

use salsa_encode::picture::Geometry;
use salsa_encode::stream::StreamError;

/// The landscape classes, smallest first; portrait classes are the same turned.
pub const LANDSCAPE: [(u16, u16); 4] = [(1280, 800), (1920, 1200), (2560, 1600), (3840, 2400)];

/// A class's free list keeps at most this many surfaces.
pub const FREE_PER_CLASS: usize = 4;

/// A surface class: its sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Class {
    pub width: u16,
    pub height: u16,
}

impl Class {
    /// Bytes a row: 4 a pixel.
    pub fn pitch(self) -> usize {
        usize::from(self.width) * 4
    }

    /// Its bytes.
    pub fn bytes(self) -> usize {
        self.pitch() * usize::from(self.height)
    }

    /// Its place in [`classes`], for the free lists.
    fn index(self) -> usize {
        classes()
            .iter()
            .position(|c| *c == self)
            .expect("one of the classes")
    }
}

/// The eight classes: the landscape ones, then the portrait ones.
pub fn classes() -> [Class; 8] {
    let mut out = [Class {
        width: 0,
        height: 0,
    }; 8];
    for (i, (w, h)) in LANDSCAPE.into_iter().enumerate() {
        out[i] = Class {
            width: w,
            height: h,
        };
        out[i + 4] = Class {
            width: h,
            height: w,
        };
    }
    out
}

/// `width` × `height` padded up to `min` (the backend's minimum sides, landscape), turned to the
/// picture's orientation.
pub fn padded(width: u16, height: u16, min: (u16, u16)) -> (u16, u16) {
    let (min_w, min_h) = if width >= height { min } else { (min.1, min.0) };
    (width.max(min_w), height.max(min_h))
}

/// The class of a picture of `width` × `height` (its coded sides), [`padded`] up to `min`: the
/// first class of its orientation that holds it. None when none does.
pub fn class_for(width: u16, height: u16, min: (u16, u16)) -> Option<Class> {
    let landscape = width >= height;
    let (w, h) = padded(width, height, min);
    classes()
        .into_iter()
        .filter(|c| (c.width >= c.height) == landscape)
        .find(|c| c.width >= w && c.height >= h)
}

/// The class a rung's picture takes: its coded sides', padded to `min`.
pub fn class_of(geometry: &Geometry, min: (u16, u16)) -> Option<Class> {
    class_for(geometry.coded_width, geometry.coded_height, min)
}

/// [`class_of`], or the encoder error a rung that no class holds fails with.
pub fn surface_class(geometry: &Geometry, min: (u16, u16)) -> Result<Class, StreamError> {
    class_of(geometry, min).ok_or_else(|| {
        StreamError::Encoder(format!(
            "no surface class holds a {}x{} picture",
            geometry.coded_width, geometry.coded_height
        ))
    })
}

/// What a backend's surfaces are: host memory on the software stand-in, device memory on NVENC.
pub trait Surface: Send + Sized + 'static {
    /// What surfaces are made and zeroed with: nothing for host memory, a CUDA stream for NVENC.
    type Device: Send + Sync + 'static;
    /// Makes a new surface of `class`, zeroed.
    fn alloc(device: &Self::Device, class: Class) -> Result<Self, String>;
    /// Fills it with zeros, and returns once it is.
    fn zero(&mut self, device: &Self::Device) -> Result<(), String>;
}

/// The pool's counts, for the stats' `broker.surfaces`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PoolStats {
    /// Surfaces held by rungs now.
    pub in_use: usize,
    /// Surfaces on the free lists now.
    pub free: usize,
    /// Surfaces zeroed when taken from a free list, since the broker started.
    pub zeroed: u64,
}

/// The surface pool, shared by every session of a broker.
pub struct Pool<S: Surface> {
    device: S::Device,
    inner: Mutex<Inner<S>>,
}

struct Inner<S> {
    free: [Vec<S>; 8],
    /// [`PoolStats::in_use`].
    in_use: usize,
    /// [`PoolStats::zeroed`].
    zeroed: u64,
}

impl<S: Surface> Pool<S> {
    /// An empty pool, whose surfaces are made with `device`.
    pub fn new(device: S::Device) -> Self {
        Self {
            device,
            inner: Mutex::new(Inner {
                free: Default::default(),
                in_use: 0,
                zeroed: 0,
            }),
        }
    }

    /// A surface of `class`: one from its free list, zeroed before it is handed out, or a new
    /// one, allocated zeroed.
    pub fn take(&self, class: Class) -> Result<S, String> {
        let reused = self.inner.lock().expect("the pool's lock").free[class.index()].pop();
        let zeroed = reused.is_some();
        let surface = match reused {
            Some(mut s) => {
                // Zeroed whoever had it before, the same session included.
                if let Err(e) = s.zero(&self.device) {
                    // It isn't handed out, nor kept: it is freed.
                    return Err(format!(
                        "zeroing a {}x{} surface: {e}",
                        class.width, class.height
                    ));
                }
                s
            }
            None => S::alloc(&self.device, class).map_err(|e| {
                format!("allocating a {}x{} surface: {e}", class.width, class.height)
            })?,
        };
        let mut inner = self.inner.lock().expect("the pool's lock");
        inner.zeroed += u64::from(zeroed);
        inner.in_use += 1;
        Ok(surface)
    }

    /// Gives back a surface of `class`: kept on its free list, or freed when that holds
    /// [`FREE_PER_CLASS`] already.
    pub fn give(&self, class: Class, surface: S) {
        let mut inner = self.inner.lock().expect("the pool's lock");
        inner.in_use = inner.in_use.saturating_sub(1);
        let list = &mut inner.free[class.index()];
        if list.len() < FREE_PER_CLASS {
            list.push(surface);
        }
    }

    /// A surface a rung held is gone without coming back (its backend couldn't return it): it
    /// no longer counts as in use.
    pub fn lost(&self) {
        let mut inner = self.inner.lock().expect("the pool's lock");
        inner.in_use = inner.in_use.saturating_sub(1);
    }

    pub fn stats(&self) -> PoolStats {
        let inner = self.inner.lock().expect("the pool's lock");
        PoolStats {
            in_use: inner.in_use,
            free: inner.free.iter().map(Vec::len).sum(),
            zeroed: inner.zeroed,
        }
    }
}

/// Host memory: the software stand-in's surfaces.
#[derive(Debug)]
pub struct HostSurface(pub Vec<u8>);

impl Surface for HostSurface {
    type Device = ();

    fn alloc(_: &(), class: Class) -> Result<Self, String> {
        Ok(Self(vec![0; class.bytes()]))
    }

    fn zero(&mut self, _: &()) -> Result<(), String> {
        self.0.fill(0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_come_in_fixed_classes() {
        let c = |w, h| class_for(w, h, (16, 16)).map(|c| (c.width, c.height));
        // Landscape: the first class that holds the coded picture.
        assert_eq!(c(16, 16), Some((1280, 800)));
        assert_eq!(c(1024, 768), Some((1280, 800)));
        assert_eq!(c(1280, 800), Some((1280, 800)));
        assert_eq!(c(1280, 802), Some((1920, 1200)));
        assert_eq!(c(1920, 1080), Some((1920, 1200)));
        assert_eq!(c(2560, 1440), Some((2560, 1600)));
        assert_eq!(c(3840, 2160), Some((3840, 2400)));
        assert_eq!(c(3840, 2400), Some((3840, 2400)));
        assert_eq!(c(3842, 2160), None);
        // Portrait: the same turned.
        assert_eq!(c(768, 1024), Some((800, 1280)));
        assert_eq!(c(1080, 1920), Some((1200, 1920)));
        assert_eq!(c(2160, 3840), Some((2400, 3840)));
        // Padded up to the backend's minimum sides, in the picture's orientation.
        assert_eq!(
            class_for(16, 16, (1300, 16)).map(|c| (c.width, c.height)),
            Some((1920, 1200))
        );
        assert_eq!(
            class_for(16, 20, (1300, 16)).map(|c| (c.width, c.height)),
            Some((1200, 1920))
        );
        // A rung's picture: its coded sides. The watch rung of a 2560 × 1440 desktop is 1280 ×
        // 720; the native rung of a 4096 × 2160 one is 2048 × 1080.
        let watch = Geometry::fit(2560, 1440, (1920, 1080));
        assert_eq!(class_of(&watch, (16, 16)).map(|c| c.width), Some(1280));
        let native = Geometry::fit(4096, 2160, (3840, 2160));
        assert_eq!(class_of(&native, (16, 16)).map(|c| c.width), Some(2560));
        // The eight classes, a surface's layout: width × 4 bytes a row.
        assert_eq!(classes().len(), 8);
        let k = Class {
            width: 1920,
            height: 1200,
        };
        assert_eq!((k.pitch(), k.bytes()), (7680, 7680 * 1200));
    }

    #[test]
    fn a_surface_is_zeroed_whenever_it_is_taken_from_the_pool() {
        let pool: Pool<HostSurface> = Pool::new(());
        let class = classes()[0];
        // A new surface is zeroed, and not counted: it was never anyone's.
        let mut a = pool.take(class).unwrap();
        assert!(a.0.iter().all(|&b| b == 0));
        assert_eq!(pool.stats().zeroed, 0);
        a.0.fill(0xFF);
        pool.give(class, a);
        assert_eq!(
            pool.stats(),
            PoolStats {
                in_use: 0,
                free: 1,
                zeroed: 0
            }
        );
        // Taken again, by anyone: zero before its first use, and counted.
        let mut b = pool.take(class).unwrap();
        assert!(b.0.iter().all(|&b| b == 0), "a reused surface is zeroed");
        assert_eq!(b.0.len(), class.bytes());
        assert_eq!(
            pool.stats(),
            PoolStats {
                in_use: 1,
                free: 0,
                zeroed: 1
            }
        );
        // Every class, both ways.
        b.0.fill(0xAB);
        pool.give(class, b);
        for class in classes() {
            let mut s = pool.take(class).unwrap();
            s.0.fill(0xFF);
            pool.give(class, s);
            let s = pool.take(class).unwrap();
            assert!(s.0.iter().all(|&b| b == 0), "{class:?}");
            pool.give(class, s);
        }
        // The first class had one on its free list already: it was zeroed twice.
        assert_eq!(pool.stats().zeroed, 10);
        // A free list keeps at most four; more are freed.
        let held: Vec<_> = (0..6).map(|_| pool.take(class).unwrap()).collect();
        for s in held {
            pool.give(class, s);
        }
        assert_eq!(pool.stats().free, 8 - 1 + FREE_PER_CLASS);
    }
}
