use memmap2::MmapMut;
use rustix::fs::{ftruncate, memfd_create, MemfdFlags};
use std::os::fd::AsFd;
use std::os::unix::io::OwnedFd;
use tiny_skia::Pixmap;
use wayland_client::protocol::{wl_buffer, wl_shm, wl_shm_pool};
use wayland_client::{Dispatch, QueueHandle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl DamageRect {
    pub fn union(self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .max(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .max(other.y.saturating_add(other.h));
        Self {
            x: x0,
            y: y0,
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }

    pub fn clamp_to(self, max_w: u32, max_h: u32) -> Option<Self> {
        let x0 = self.x.min(max_w);
        let y0 = self.y.min(max_h);
        let x1 = self.x.saturating_add(self.w).min(max_w);
        let y1 = self.y.saturating_add(self.h).min(max_h);
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Self {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            })
        }
    }
}

pub struct ShmBuffer {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: wl_shm::Format,
    _fd: OwnedFd,
    mmap: MmapMut,
    pool: wl_shm_pool::WlShmPool,
    pub buffer: wl_buffer::WlBuffer,
}

impl ShmBuffer {
    pub fn create<D>(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<D>,
        width: u32,
        height: u32,
        format: wl_shm::Format,
        buffer_udata: BufferSlot,
    ) -> Result<Self, String>
    where
        D: Dispatch<wl_shm_pool::WlShmPool, ()>
            + Dispatch<wl_buffer::WlBuffer, BufferSlot>
            + 'static,
    {
        let stride = width.checked_mul(4).ok_or("buffer stride overflow")?;
        let byte_len = (stride as usize)
            .checked_mul(height as usize)
            .ok_or("buffer size overflow")?;
        if byte_len == 0 {
            return Err("zero-sized shm buffer".to_string());
        }

        let fd = memfd_create(c"mugiwara-shm", MemfdFlags::CLOEXEC)
            .map_err(|e| format!("memfd_create failed: {e}"))?;
        ftruncate(&fd, byte_len as u64).map_err(|e| format!("ftruncate failed: {e}"))?;
        let mmap =
            unsafe { MmapMut::map_mut(&fd).map_err(|e| format!("mmap shm buffer failed: {e}"))? };
        let pool = shm.create_pool(fd.as_fd(), byte_len as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            buffer_udata,
        );
        Ok(Self {
            width,
            height,
            stride,
            format,
            _fd: fd,
            mmap,
            pool,
            buffer,
        })
    }

    pub fn data(&self) -> &[u8] {
        &self.mmap
    }

    pub fn write_pixmap_argb8888(&mut self, pixmap: &Pixmap) {
        let src = pixmap.data();
        let dst = &mut self.mmap[..];
        let copy_len = src.len().min(dst.len());
        // tiny-skia stores premultiplied RGBA; Wayland ARGB8888 (LE) is premultiplied BGRA.
        for (d, &s) in dst[..copy_len]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src[..copy_len].as_chunks::<4>().0.iter())
        {
            let px = u32::from_ne_bytes(s);
            let swapped =
                (px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16);
            *d = swapped.to_ne_bytes();
        }
    }

    pub fn write_pixmap_argb8888_rect(&mut self, pixmap: &Pixmap, rect: DamageRect) {
        let max_w = pixmap.width().min(self.width);
        let max_h = pixmap.height().min(self.height);
        let Some(r) = rect.clamp_to(max_w, max_h) else {
            return;
        };
        let src = pixmap.data();
        let dst = &mut self.mmap[..];
        let src_stride = pixmap.width() as usize * 4;
        let dst_stride = self.stride as usize;
        let x0 = r.x as usize * 4;
        let row_bytes = r.w as usize * 4;
        for row in r.y..r.y + r.h {
            let s_off = row as usize * src_stride + x0;
            let d_off = row as usize * dst_stride + x0;
            if s_off + row_bytes > src.len() || d_off + row_bytes > dst.len() {
                break;
            }
            for (d, &s) in dst[d_off..d_off + row_bytes]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src[s_off..s_off + row_bytes].as_chunks::<4>().0.iter())
            {
                let px = u32::from_ne_bytes(s);
                let swapped =
                    (px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16);
                *d = swapped.to_ne_bytes();
            }
        }
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

#[derive(Debug, Clone, Copy)]
pub enum BufferSlot {
    Overlay(usize),
    SnapPreview(usize),
    Dock(usize),
    Capture,
}

pub struct DoubleBuffer {
    slots: [Option<ShmBuffer>; 2],
    in_use: [bool; 2],
    full_dirty: [bool; 2],
    pending_damage: [Option<DamageRect>; 2],
}

impl DoubleBuffer {
    pub fn new() -> Self {
        Self {
            slots: [None, None],
            in_use: [false, false],
            full_dirty: [true, true],
            pending_damage: [None, None],
        }
    }

    pub fn release(&mut self, idx: usize) {
        if idx < 2 {
            self.in_use[idx] = false;
        }
    }

    pub fn clear(&mut self) {
        self.slots = [None, None];
        self.in_use = [false, false];
        self.full_dirty = [true, true];
        self.pending_damage = [None, None];
    }

    pub fn prewarm_slot0<D>(
        &mut self,
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<D>,
        width: u32,
        height: u32,
        slot: BufferSlot,
    ) where
        D: Dispatch<wl_shm_pool::WlShmPool, ()>
            + Dispatch<wl_buffer::WlBuffer, BufferSlot>
            + 'static,
    {
        let needs_alloc = match &self.slots[0] {
            Some(buf) => buf.width != width || buf.height != height,
            None => true,
        };
        if needs_alloc {
            if let Ok(mut buf) =
                ShmBuffer::create(shm, qh, width, height, wl_shm::Format::Argb8888, slot)
            {
                // Fault backing pages upfront so the first overlay open doesn't stall on mmap faults.
                buf.mmap.fill(0);
                self.slots[0] = Some(buf);
                self.in_use[0] = false;
                self.full_dirty = [true, true];
                self.pending_damage = [None, None];
            }
        }
    }

    fn plan_slot_damage(
        &mut self,
        idx: usize,
        width: u32,
        height: u32,
        damage: Option<DamageRect>,
    ) -> (Option<DamageRect>, DamageRect) {
        let full = DamageRect {
            x: 0,
            y: 0,
            w: width,
            h: height,
        };
        let other = 1 - idx;
        let clamped = damage.and_then(|r| r.clamp_to(width, height));
        match clamped {
            None => {
                self.full_dirty[idx] = false;
                self.pending_damage[idx] = None;
                self.full_dirty[other] = true;
                self.pending_damage[other] = None;
                (None, full)
            }
            Some(r) if self.full_dirty[idx] => {
                self.full_dirty[idx] = false;
                self.pending_damage[idx] = None;
                self.pending_damage[other] =
                    Some(self.pending_damage[other].map_or(r, |p| p.union(r)));
                (None, full)
            }
            Some(r) => {
                let copy_rect = self.pending_damage[idx].map_or(r, |p| p.union(r));
                self.pending_damage[idx] = None;
                self.pending_damage[other] =
                    Some(self.pending_damage[other].map_or(r, |p| p.union(r)));
                (Some(copy_rect), r)
            }
        }
    }

    pub fn acquire_and_write_damaged<D, F>(
        &mut self,
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<D>,
        pixmap: &Pixmap,
        make_slot: F,
        damage: Option<DamageRect>,
    ) -> Result<(&wl_buffer::WlBuffer, DamageRect), String>
    where
        D: Dispatch<wl_shm_pool::WlShmPool, ()>
            + Dispatch<wl_buffer::WlBuffer, BufferSlot>
            + 'static,
        F: FnOnce(usize) -> BufferSlot,
    {
        let width = pixmap.width();
        let height = pixmap.height();
        let idx = if !self.in_use[0] {
            0
        } else if !self.in_use[1] {
            1
        } else {
            // Fallback: reuse slot 0 if compositor hasn't sent Release yet.
            0
        };

        let needs_alloc = match &self.slots[idx] {
            Some(buf) => buf.width != width || buf.height != height,
            None => true,
        };
        if needs_alloc {
            self.slots[idx] = Some(ShmBuffer::create(
                shm,
                qh,
                width,
                height,
                wl_shm::Format::Argb8888,
                make_slot(idx),
            )?);
            self.full_dirty = [true, true];
            self.pending_damage = [None, None];
        }
        self.in_use[idx] = true;
        let (copy_rect, surface_dmg) = self.plan_slot_damage(idx, width, height, damage);
        let buf = self.slots[idx].as_mut().unwrap();
        match copy_rect {
            Some(r) => buf.write_pixmap_argb8888_rect(pixmap, r),
            None => buf.write_pixmap_argb8888(pixmap),
        }
        Ok((&buf.buffer, surface_dmg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_rect_union_clamp_and_buffer_age_propagation() {
        let a = DamageRect {
            x: 10,
            y: 20,
            w: 30,
            h: 40,
        };
        let b = DamageRect {
            x: 25,
            y: 10,
            w: 50,
            h: 35,
        };
        assert_eq!(
            a.union(b),
            DamageRect {
                x: 10,
                y: 10,
                w: 65,
                h: 50
            }
        );
        assert_eq!(
            DamageRect {
                x: 90,
                y: 90,
                w: 50,
                h: 50
            }
            .clamp_to(100, 100),
            Some(DamageRect {
                x: 90,
                y: 90,
                w: 10,
                h: 10
            })
        );
        assert_eq!(
            DamageRect {
                x: 120,
                y: 0,
                w: 10,
                h: 10
            }
            .clamp_to(100, 100),
            None
        );

        let mut db = DoubleBuffer::new();
        // Frame 1 on slot 0: full_dirty forces full copy & full damage, queues damage for slot 1.
        let (c1, d1) = db.plan_slot_damage(0, 100, 100, Some(a));
        assert_eq!(c1, None);
        assert_eq!(
            d1,
            DamageRect {
                x: 0,
                y: 0,
                w: 100,
                h: 100
            }
        );
        // Frame 2 on slot 1: still full_dirty[1], copies full & queues b onto slot 0.
        let (c2, d2) = db.plan_slot_damage(1, 100, 100, Some(b));
        assert_eq!(c2, None);
        assert_eq!(
            d2,
            DamageRect {
                x: 0,
                y: 0,
                w: 100,
                h: 100
            }
        );
        // Frame 3 on slot 0: clean! Copies union(pending b, new c), reports only c as surface damage.
        let c = DamageRect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        let (c3, d3) = db.plan_slot_damage(0, 100, 100, Some(c));
        assert_eq!(c3, Some(b.union(c)));
        assert_eq!(d3, c);
        // Frame 4 full reset marks other slot full_dirty.
        let (c4, d4) = db.plan_slot_damage(0, 100, 100, None);
        assert_eq!(c4, None);
        assert_eq!(
            d4,
            DamageRect {
                x: 0,
                y: 0,
                w: 100,
                h: 100
            }
        );
        assert!(db.full_dirty[1]);
    }
}
