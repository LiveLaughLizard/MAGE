use super::*;
use spa::buffer::Data;
use std::os::fd::{FromRawFd, OwnedFd};

unsafe extern "C" {
    fn mage_render() -> i32;
    fn mage_gpu_layout(format: u32, modifier: u64) -> i32;
    fn mage_configure(stream: *mut pw::sys::pw_stream, planes: i32) -> i32;
    fn mage_acquire(
        buf: *const spa::sys::spa_buffer,
        fd: *mut i32,
        handle: *mut u32,
        point: *mut u64,
    ) -> i32;
    fn mage_release(buf: *const spa::sys::spa_buffer, fd: i32, handle: u32, point: u64) -> i32;
    fn mage_gpu_read(
        format: u32,
        modifier: u64,
        range: u32,
        matrix: u32,
        width: i32,
        height: i32,
        count: i32,
        fds: *const i32,
        offsets: *const i32,
        strides: *const i32,
        rgba: *mut u8,
    ) -> i32;
}

fn render() -> Option<OwnedFd> {
    let fd = unsafe { mage_render() };
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn available() -> bool {
    render().is_some()
}

pub(super) fn configure(stream: &pw::stream::Stream, planes: usize) -> Result<()> {
    ensure!(unsafe { mage_configure(stream.as_raw_ptr(), planes as i32) } >= 0);
    Ok(())
}

pub(super) struct Fence {
    fd: i32,
    handle: u32,
    point: u64,
}

impl Fence {
    pub(super) fn acquire(raw: &spa::sys::spa_buffer) -> Result<Self> {
        let mut f = Self {
            fd: -1,
            handle: 0,
            point: 0,
        };
        ensure!(unsafe { mage_acquire(raw, &mut f.fd, &mut f.handle, &mut f.point) } >= 0);
        Ok(f)
    }

    pub(super) fn blocks(&self) -> usize {
        if self.fd >= 0 { 2 } else { 0 }
    }

    pub(super) fn release(self, raw: &spa::sys::spa_buffer) -> Result<()> {
        if self.fd >= 0 {
            ensure!(unsafe { mage_release(raw, self.fd, self.handle, self.point) } == 0);
        }
        Ok(())
    }
}

pub(super) fn fourcc(pixel: u32) -> Option<u32> {
    Some(u32::from_le_bytes(*match Video::from_raw(pixel) {
        Video::BGRx => b"XR24",
        Video::RGBx => b"XB24",
        Video::BGRA => b"AR24",
        Video::RGBA => b"AB24",
        Video::xRGB => b"BX24",
        Video::xBGR => b"RX24",
        Video::ARGB => b"BA24",
        Video::ABGR => b"RA24",
        Video::BGR => b"RG24",
        Video::RGB => b"BG24",
        Video::NV12 => b"NV12",
        Video::NV21 => b"NV21",
        Video::I420 => b"YU12",
        Video::YV12 => b"YV12",
        Video::YUY2 => b"YUYV",
        Video::UYVY => b"UYVY",
        _ => return None,
    }))
}

pub(super) fn count(pixel: u32, modifier: u64) -> Option<usize> {
    if matches!(modifier, 0 | 0x00ff_ffff_ffff_ffff | u64::MAX) {
        return None;
    }
    let n = unsafe { mage_gpu_layout(fourcc(pixel)?, modifier) };
    (1..=4).contains(&n).then_some(n as usize)
}

pub(super) fn read(offer: Offer, data: &[Data]) -> Option<RgbaImage> {
    let (pixel, w, h) = offer.format;
    let video = Video::from_raw(pixel);
    let (range, matrix) = offer.color();
    if !(1..=4).contains(&data.len()) {
        return None;
    }
    let mut fds = [-1; 4];
    let mut offsets = [0; 4];
    let mut strides = [0; 4];
    for (i, plane) in data.iter().enumerate() {
        let raw = plane.as_raw();
        let c = plane.chunk();
        let rows = match (i, video) {
            (0, _) => h,
            (1, Video::NV12 | Video::NV21) | (1 | 2, Video::I420 | Video::YV12) => h.div_ceil(2),
            _ => 1,
        };
        let stride = u32::try_from(c.stride()).ok()?;
        if c.offset().checked_add(c.size())? > raw.maxsize || stride.checked_mul(rows)? > c.size() {
            return None;
        }
        fds[i] = raw.fd.try_into().ok()?;
        offsets[i] = raw.mapoffset.checked_add(c.offset())?.try_into().ok()?;
        strides[i] = c.stride();
    }
    let mut image = RgbaImage::new(w, h);
    let ok = unsafe {
        mage_gpu_read(
            fourcc(pixel)?,
            offer.modifier,
            range,
            matrix,
            w as i32,
            h as i32,
            data.len() as i32,
            fds.as_ptr(),
            offsets.as_ptr(),
            strides.as_ptr(),
            image.as_mut_ptr(),
        )
    };
    (ok == 1).then_some(image)
}
