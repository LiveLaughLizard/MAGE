//! Bounded capture using only the reviewed portal connection. A video
//! frame does not establish input coordinates or grant permission to act.
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use pipewire as pw;
use pw::{properties::properties, spa, stream::StreamState};
use spa::{
    param::video::{VideoFormat as Video, VideoInfoRaw},
    pod::Pod,
    sys::{
        SPA_VIDEO_COLOR_MATRIX_BT601 as BT601, SPA_VIDEO_COLOR_MATRIX_BT709 as BT709,
        SPA_VIDEO_COLOR_MATRIX_BT2020 as BT2020, SPA_VIDEO_COLOR_RANGE_0_255 as FULL,
        SPA_VIDEO_COLOR_RANGE_16_235 as LIMITED,
    },
};
use std::{
    cell::RefCell,
    os::fd::OwnedFd,
    rc::Rc,
    time::{Duration, Instant},
};

type Format = (u32, u32, u32);
mod color;
use color::Profile;
pub(super) use color::color_supported;
#[cfg(assist_gpu)]
mod gpu;
pub(super) mod observe;
mod planes;
mod transform;

pub(super) fn layout_supported(_pixel: u32, modifier: u64) -> bool {
    if modifier == 0 {
        return true;
    }
    #[cfg(assist_gpu)]
    return gpu::count(_pixel, modifier).is_some();
    #[cfg(not(assist_gpu))]
    false
}

#[derive(Clone, Copy)]
pub(super) struct Offer {
    pub format: Format,
    pub dma: bool,
    pub modifier: u64,
    pub range: Option<u32>,
    pub matrix: Option<u32>,
    pub transfer: Option<u32>,
    pub primaries: Option<u32>,
}

impl Offer {
    // Pin missing fields to the original studio-swing BT.601 defaults.
    fn color(self) -> (u32, u32) {
        (self.range.unwrap_or(LIMITED), self.matrix.unwrap_or(BT601))
    }
}

#[cfg(test)]
fn test_offer(format: Format, dma: bool) -> Offer {
    Offer {
        format,
        dma,
        modifier: 0,
        range: None,
        matrix: None,
        transfer: None,
        primaries: None,
    }
}

fn depth(pixel: Video, width: u32) -> Option<usize> {
    match pixel {
        Video::RGBx
        | Video::BGRx
        | Video::xRGB
        | Video::xBGR
        | Video::RGBA
        | Video::BGRA
        | Video::ARGB
        | Video::ABGR
        | Video::xRGB_210LE
        | Video::xBGR_210LE
        | Video::ARGB_210LE
        | Video::ABGR_210LE
        | Video::RGBx_102LE
        | Video::BGRx_102LE
        | Video::RGBA_102LE
        | Video::BGRA_102LE => Some(4),
        Video::RGB | Video::BGR => Some(3),
        Video::YUY2 | Video::UYVY if width.is_multiple_of(2) => Some(2),
        Video::GRAY8 => Some(1),
        _ => None,
    }
}

fn planar(pixel: Video) -> bool {
    matches!(pixel, Video::I420 | Video::YV12 | Video::NV12 | Video::NV21)
}

fn yuv(pixel: Video) -> bool {
    planar(pixel) || matches!(pixel, Video::YUY2 | Video::UYVY)
}

pub(super) fn supported((pixel, w, h): Format, range: Option<u32>, matrix: Option<u32>) -> bool {
    let pixel = Video::from_raw(pixel);
    if yuv(pixel)
        && (range.is_some_and(|r| !matches!(r, LIMITED | FULL))
            || matrix.is_some_and(|m| !matches!(m, BT601 | BT709 | BT2020)))
    {
        return false;
    }
    if planar(pixel) {
        w.is_multiple_of(2) && h.is_multiple_of(2)
    } else {
        depth(pixel, w).is_some()
    }
}

#[cfg(test)]
fn request(format: Format, dma: bool) -> Result<Vec<u8>> {
    request_layout(test_offer(format, dma))
}

fn request_layout(offer: Offer) -> Result<Vec<u8>> {
    use spa::param::{ParamType, format::*};
    ensure!(
        Profile::for_offer(offer).is_some(),
        "Unsupported video color."
    );
    let (pixel, width, height) = offer.format;
    let (range, matrix) = offer.color();
    let mut format = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Id,
            spa::param::video::VideoFormat::from_raw(pixel)
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Rectangle,
            spa::utils::Rectangle { width, height }
        ),
    );
    if offer.dma {
        let mut modifier = spa::pod::property!(
            FormatProperties::VideoModifier,
            spa::pod::Value::Long(offer.modifier as i64)
        );
        modifier.flags = spa::pod::PropertyFlags::MANDATORY;
        format.properties.push(modifier);
    }
    // Require a known matrix and range even if EnumFormat left them open.
    if yuv(Video::from_raw(pixel)) {
        format.properties.extend([
            spa::pod::property!(
                FormatProperties::VideoColorRange,
                spa::pod::Value::Id(spa::utils::Id(range))
            ),
            spa::pod::property!(
                FormatProperties::VideoColorMatrix,
                spa::pod::Value::Id(spa::utils::Id(matrix))
            ),
        ]);
    }
    let rgb = !yuv(Video::from_raw(pixel));
    for (key, value) in [
        (FormatProperties::VideoTransferFunction, offer.transfer),
        (FormatProperties::VideoColorPrimaries, offer.primaries),
        (
            FormatProperties::VideoColorRange,
            offer.range.filter(|_| rgb),
        ),
        (
            FormatProperties::VideoColorMatrix,
            offer.matrix.filter(|_| rgb),
        ),
    ] {
        if let Some(value) = value {
            format.properties.push(spa::pod::property!(
                key,
                spa::pod::Value::Id(spa::utils::Id(value))
            ));
        }
    }
    Ok(spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(format),
    )
    .map_err(|_| anyhow::anyhow!("Invalid video request."))?
    .0
    .into_inner())
}

#[cfg(test)]
fn matches_offer(param: Option<&Pod>, selected: Format, dma: bool) -> bool {
    matches_layout(param, test_offer(selected, dma))
}

fn matches_layout(param: Option<&Pod>, offer: Offer) -> bool {
    let mut info = VideoInfoRaw::new();
    param.is_some_and(|p| info.parse(p).is_ok())
        && (
            info.format().as_raw(),
            info.size().width,
            info.size().height,
        ) == offer.format
        && info.as_raw().modifier == offer.modifier
        // A modifier can be present even when its numeric value is zero.
        && info.as_raw().flags & !spa::sys::SPA_VIDEO_FLAG_VARIABLE_FPS
            == if offer.dma { spa::sys::SPA_VIDEO_FLAG_MODIFIER } else { 0 }
        && info.transfer_function() == offer.transfer.unwrap_or_default()
        && info.color_primaries() == offer.primaries.unwrap_or_default()
        && Profile::for_offer(offer).is_some()
        && (info.color_range(), info.color_matrix()) == if yuv(info.format()) {
            offer.color()
        } else {
            (offer.range.unwrap_or_default(), offer.matrix.unwrap_or_default())
        }
        && supported(
            offer.format,
            Some(info.color_range()),
            Some(info.color_matrix()),
        )
}

// Scale the inverse YCbCr coefficients by 256 and round to nearest.
// Limited range expands 219 luma and 224 chroma steps to 255.
fn converter(offer: Offer) -> Option<impl Fn(u8, u8, u8) -> [u8; 4]> {
    let profile = Profile::for_offer(offer)?;
    let (offset, scale, rv, gu, gv, bu) = match offer.color() {
        (LIMITED, BT601) => (16, 298, 409, 100, 208, 516),
        (FULL, BT601) => (0, 256, 359, 88, 183, 454),
        (LIMITED, BT709) => (16, 298, 459, 55, 136, 541),
        (FULL, BT709) => (0, 256, 403, 48, 120, 475),
        (LIMITED, BT2020) => (16, 298, 430, 48, 167, 548),
        (FULL, BT2020) => (0, 256, 377, 42, 146, 482),
        _ => return None,
    };
    Some(move |y, u, v| {
        let luma = scale * (i32::from(y) - offset);
        let u = i32::from(u) - 128;
        let v = i32::from(v) - 128;
        let channel = |chroma: i32| ((luma + chroma + 128) >> 8).clamp(0, 255) as u8;
        profile.rgba([
            channel(rv * v),
            channel(-gu * u - gv * v),
            channel(bu * u),
            255,
        ])
    })
}

// One SPA chunk supplies only the luma stride. Accept contiguous 4:2:0
// with full padded rows, not independently aligned planes or trailing bytes.
fn decode420(offer: Offer, stride: usize, data: &[u8]) -> Option<RgbaImage> {
    let (pixel, w, h) = offer.format;
    if !w.is_multiple_of(2)
        || !h.is_multiple_of(2)
        || !stride.is_multiple_of(2)
        || stride < w as usize
    {
        return None;
    }
    let size = stride.checked_mul(h as usize)?;
    let (luma, chroma) = data.split_at_checked(size)?;
    if chroma.len() != size / 2 {
        return None;
    }
    let (first, second) = chroma.split_at(size / 4);
    let y = (stride, luma);
    match Video::from_raw(pixel) {
        Video::I420 | Video::YV12 => {
            planes::convert(offer, &[y, (stride / 2, first), (stride / 2, second)])
        }
        _ => planes::convert(offer, &[y, (stride, chroma)]),
    }
}

#[cfg(test)]
fn decode(format: Format, stride: i32, data: &[u8]) -> Option<RgbaImage> {
    decode_frame(test_offer(format, false), stride, data)
}

fn decode_frame(offer: Offer, stride: i32, data: &[u8]) -> Option<RgbaImage> {
    let profile = Profile::for_offer(offer)?;
    let (pixel, w, h) = offer.format;
    let pixel = Video::from_raw(pixel);
    let stride = usize::try_from(stride).ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16_777_216 {
        return None;
    }
    if planar(pixel) {
        return decode420(offer, stride, data);
    }
    let depth = depth(pixel, w)?;
    let row = (w as usize).checked_mul(depth)?;
    let end = stride
        .checked_mul(h.checked_sub(1)? as usize)?
        .checked_add(row)?;
    if stride < row || end > data.len() {
        return None;
    }
    let mut rgba = RgbaImage::new(w, h);
    // Process the common desktop layouts as whole rows. Per-pixel format
    // checks and image iterators can take longer than a frame in debug builds.
    if profile == Profile::Sdr && matches!(pixel, Video::BGRx | Video::BGRA) {
        let opaque = pixel == Video::BGRx;
        for (src, dst) in data[..end].chunks(stride).zip(rgba.chunks_mut(row)) {
            let src = src[..row].as_chunks::<4>().0;
            let dst = dst.as_chunks_mut::<4>().0;
            for (p, out) in src.iter().zip(dst) {
                *out = [p[2], p[1], p[0], if opaque { 255 } else { p[3] }];
            }
        }
        return Some(rgba);
    }
    for (src, mut out) in data[..end].chunks(stride).zip(rgba.rows_mut()) {
        if depth == 2 {
            let rgb = converter(offer)?;
            for p in src[..row].as_chunks::<4>().0 {
                let (y0, u, y1, v) = if pixel == Video::YUY2 {
                    (p[0], p[1], p[2], p[3])
                } else {
                    (p[1], p[0], p[3], p[2])
                };
                *out.next()? = image::Rgba(rgb(y0, u, v));
                *out.next()? = image::Rgba(rgb(y1, u, v));
            }
            continue;
        }
        for (p, dst) in src[..row].chunks_exact(depth).zip(out) {
            let rgba = match pixel {
                Video::RGB | Video::RGBx => [p[0], p[1], p[2], 255],
                Video::BGR | Video::BGRx => [p[2], p[1], p[0], 255],
                Video::RGBA => [p[0], p[1], p[2], p[3]],
                Video::BGRA => [p[2], p[1], p[0], p[3]],
                Video::xRGB => [p[1], p[2], p[3], 255],
                Video::xBGR => [p[3], p[2], p[1], 255],
                Video::ARGB => [p[1], p[2], p[3], p[0]],
                Video::ABGR => [p[3], p[2], p[1], p[0]],
                Video::GRAY8 => [p[0], p[0], p[0], 255],
                _ => {
                    *dst = image::Rgba(profile.packed10(pixel, p)?);
                    continue;
                }
            };
            *dst = image::Rgba(profile.rgba(rgba));
        }
    }
    Some(rgba)
}

#[derive(Default)]
struct Delivery {
    #[cfg(test)]
    read_started: Option<Instant>,
    negotiated: bool,
    failure: Option<&'static str>,
    last: Option<Instant>,
    period: Option<Duration>,
    pending: Option<RgbaImage>,
    orientation: Option<u32>,
}

impl Delivery {
    fn queue(&mut self, orientation: u32, frame: RgbaImage) {
        if self.failure.is_some() || self.orientation.is_some_and(|old| old != orientation) {
            self.failure
                .get_or_insert("the monitor orientation changed");
            self.pending = None;
            return;
        }
        self.orientation = Some(orientation);
        self.pending = Some(frame);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    First,
    Continuous,
}

pub(super) const PERIOD: Duration = Duration::from_millis(250);

impl Delivery {
    fn ready(&self, mode: Mode, now: Instant) -> bool {
        self.negotiated
            && self.failure.is_none()
            && self.pending.is_none()
            && self.last.is_none_or(|last| {
                mode == Mode::Continuous
                    && now.duration_since(last) >= self.period.unwrap_or(PERIOD)
            })
    }
}

pub(super) async fn receive_reviewed(
    socket: OwnedFd,
    node: u32,
    remote: OwnedFd,
) -> Result<((u64, u32), RgbaImage)> {
    let mut image = None;
    let serial = capture(
        socket,
        node,
        remote,
        Duration::from_secs(5),
        Mode::First,
        |frame| {
            image = Some(frame);
            Ok(PERIOD)
        },
    )
    .await?;
    Ok((serial, image.context("No valid video frame arrived.")?))
}

// Never include remote error strings or encoder details in the CLI diagnostic.
#[derive(Debug)]
pub(super) struct CaptureFailure(pub(super) &'static str);

impl std::fmt::Display for CaptureFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PipeWire: {}.", self.0)
    }
}

impl std::error::Error for CaptureFailure {}

pub(super) fn diagnostic(error: &anyhow::Error) -> String {
    error.downcast_ref::<CaptureFailure>().map_or_else(
        || "PipeWire: could not initialize the capture stream.".into(),
        ToString::to_string,
    )
}

pub(super) async fn receive_continuous(
    socket: OwnedFd,
    node: u32,
    remote: OwnedFd,
    duration: Duration,
    deliver: impl FnMut(RgbaImage) -> Result<Duration>,
) -> Result<()> {
    capture(socket, node, remote, duration, Mode::Continuous, deliver)
        .await
        .map(|_| ())
}

async fn capture(
    socket: OwnedFd,
    node: u32,
    remote: OwnedFd,
    duration: Duration,
    mode: Mode,
    mut deliver: impl FnMut(RgbaImage) -> Result<Duration>,
) -> Result<(u64, u32)> {
    ensure!(
        !duration.is_zero() && duration <= Duration::from_secs(60),
        "Capture needs a positive duration of at most 60 seconds."
    );
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let observer = super::registry::observer(&socket)
        .and_then(|fd| Ok(context.connect_fd_rc(fd, None)?))
        .context(CaptureFailure(
            "could not verify the local PipeWire server for link checks",
        ))?;
    let core = context
        .connect_fd_rc(socket, None)
        .context(CaptureFailure("could not connect to the portal remote"))?;
    let (serial, selected, check_source) =
        super::registry::watch(&core, &observer, &main, node).await?;
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "MAGE reviewed monitor",
        properties! {
            "media.type" => "Video",
            "media.category" => "Capture",
            "media.role" => "Screen",
            "node.name" => "MageMonitor",
            "target.object" => serial.to_string(),
            "node.dont-fallback" => "true",
            "node.dont-reconnect" => "true"
        },
    )?;
    let check_source = Rc::new(check_source);
    let linked = check_source.clone();
    let state = Rc::new(RefCell::new(Delivery::default()));
    let _listener = stream
        .add_local_listener_with_user_data(state.clone())
        .state_changed(|_, state, _, next| {
            if matches!(next, StreamState::Error(_) | StreamState::Unconnected) {
                state
                    .borrow_mut()
                    .failure
                    .get_or_insert("the video stream disconnected");
            }
        })
        .param_changed(move |stream, state, id, param| {
            if id == spa::param::ParamType::Format.as_raw() {
                let failure = if !matches_layout(param, selected) {
                    Some("the negotiated format does not match the selected layout")
                } else if transform::configure(stream, selected).is_err() {
                    Some("could not configure video buffers")
                } else {
                    None
                };
                let mut s = state.borrow_mut();
                s.negotiated = failure.is_none();
                s.failure = s.failure.or(failure);
            }
        })
        .process(move |stream, state| {
            let mut s = state.borrow_mut();
            // A target property is a request, not evidence of the actual link.
            let wanted =
                s.ready(mode, Instant::now()) && matches!(linked(stream.node_id()), Ok(true));
            #[cfg(test)]
            if wanted {
                s.read_started = Some(Instant::now());
            }
            match planes::receive(stream, selected, wanted) {
                Ok(Some((orientation, mut frame))) => {
                    // GPU imports bypass the CPU decoders and return nonlinear RGB.
                    if selected.modifier != 0 {
                        let Some(profile) = Profile::for_offer(selected) else {
                            s.failure = Some("unsupported color profile");
                            return;
                        };
                        if profile != Profile::Sdr {
                            for pixel in frame.pixels_mut() {
                                pixel.0 = profile.rgba(pixel.0);
                            }
                        }
                    }
                    s.queue(orientation, frame)
                }
                Ok(None) => (),
                Err(_) => {
                    s.failure.get_or_insert(if selected.dma {
                        "could not read a DMA-BUF frame"
                    } else {
                        "could not read a shared-memory frame"
                    });
                }
            }
        })
        .register()?;
    let bytes = request_layout(selected)?;
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node),
            pw::stream::StreamFlags::AUTOCONNECT
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::DONT_RECONNECT,
            &mut [Pod::from_bytes(&bytes).context("Malformed format.")?],
        )
        .context(CaptureFailure("could not connect the video stream"))?;
    let deadline = Instant::now() + duration;
    let first = tokio::sync::Notify::new();
    let mut failure = "the remote disconnected or capture stopped";
    super::authorization::retain(
        remote,
        || {
            super::super::check()?;
            // Give portal revocation a poll between readback and delivery.
            // Pump queued display changes before releasing the pending frame.
            let pending = state.borrow().pending.is_some();
            if main.loop_().iterate(Duration::ZERO) < 0 {
                failure = "the event loop failed";
                return Err(failure.into());
            }
            if let Some(reason) = state.borrow().failure {
                failure = reason;
                return Err(reason.into());
            }
            if check_source(stream.node_id()).is_err() {
                failure = "the source or its link failed validation";
                return Err(failure.into());
            }
            if !pending {
                return Ok(());
            }
            let frame = state.borrow_mut().pending.take();
            if let Some(frame) = frame {
                super::super::check()?;
                if !matches!(check_source(stream.node_id()), Ok(true)) {
                    failure = "the verified video link disappeared";
                    return Err(failure.into());
                }
                let now = Instant::now();
                if now < deadline {
                    #[cfg(test)]
                    if std::env::var_os("MAGE_TEST_OBSERVE").is_some() {
                        let start = state.borrow().read_started.unwrap();
                        eprintln!("read_us={}", now.duration_since(start).as_micros());
                    }
                    state.borrow_mut().last = Some(now);
                    let period = deliver(frame).map_err(|_| {
                        failure = "frame delivery or encoding failed";
                        failure.to_string()
                    })?;
                    state.borrow_mut().period = Some(period.max(PERIOD));
                    if mode == Mode::First {
                        first.notify_one();
                    }
                }
            }
            Ok(())
        },
        async {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline.into()) => (),
                _ = first.notified() => (),
            }
        },
    )
    .await
    .map_err(|_| CaptureFailure(failure))?;
    if state.borrow().last.is_none() {
        let reason = if !matches!(check_source(stream.node_id()), Ok(true)) {
            "no verified link to the selected source before timeout"
        } else if !state.borrow().negotiated {
            "format negotiation timed out"
        } else {
            "no usable frame arrived before timeout"
        };
        return Err(CaptureFailure(reason).into());
    }
    Ok((
        serial,
        state.borrow().orientation.context("Missing orientation.")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_resize_and_modifier_substitution_invalidate_the_reviewed_format() {
        let selected = (Video::BGRx.as_raw(), 320, 240);
        let layout = 0x0200_0000_28a6_bf04;
        let offer = Offer {
            modifier: layout,
            ..test_offer(selected, true)
        };
        let bytes = request_layout(offer).unwrap();
        let param = Pod::from_bytes(&bytes);
        assert!(matches_layout(param, offer));
        assert!(!matches_layout(param, test_offer(selected, true)));
        let mut resized = offer;
        resized.format = (selected.0, 640, 480);
        assert!(!matches_layout(param, resized));
        assert!(!layout_supported(selected.0, 0x00ff_ffff_ffff_ffff));
        assert!(!layout_supported(u32::MAX, layout));
    }

    #[test]
    fn diagnostic_only_displays_local_capture_stages() {
        let error = anyhow::anyhow!("private remote detail");
        assert!(!diagnostic(&error).contains("private"));
        let error = error.context(CaptureFailure("invalid format offer"));
        assert_eq!(diagnostic(&error), "PipeWire: invalid format offer.");
    }

    #[test]
    fn continuous_capture_requires_a_free_slot_and_a_fresh_period() {
        let now = Instant::now();
        let mut delivery = Delivery::default();
        assert!(!delivery.ready(Mode::Continuous, now));
        delivery.negotiated = true;
        assert!(delivery.ready(Mode::Continuous, now));
        delivery.pending = Some(RgbaImage::new(1, 1));
        assert!(!delivery.ready(Mode::Continuous, now));
        delivery.pending = None;
        delivery.last = Some(now);
        assert!(!delivery.ready(Mode::Continuous, now + PERIOD / 2));
        assert!(!delivery.ready(Mode::First, now + PERIOD));
        assert!(delivery.ready(Mode::Continuous, now + PERIOD));
        delivery.failure = Some("disconnected");
        assert!(!delivery.ready(Mode::Continuous, now + PERIOD));
    }

    #[test]
    fn packed_video_matches_rgba_reference() {
        for (pixel, bytes) in [
            (7, [1, 2, 3, 4, 0, 4, 5, 6, 7]),
            (8, [3, 2, 1, 4, 0, 6, 5, 4, 7]),
            (9, [4, 1, 2, 3, 0, 7, 4, 5, 6]),
            (10, [4, 3, 2, 1, 0, 7, 6, 5, 4]),
            (11, [1, 2, 3, 4, 0, 4, 5, 6, 7]),
            (12, [3, 2, 1, 4, 0, 6, 5, 4, 7]),
            (13, [4, 1, 2, 3, 0, 7, 4, 5, 6]),
            (14, [4, 3, 2, 1, 0, 7, 6, 5, 4]),
            (15, [1, 2, 3, 0, 0, 4, 5, 6, 0]),
            (16, [3, 2, 1, 0, 0, 6, 5, 4, 0]),
        ] {
            let fmt = (pixel, 1, 2);
            let alpha = matches!(pixel, 11..=14);
            assert_eq!(
                decode(fmt, 5, &bytes).unwrap().as_raw(),
                &[
                    1,
                    2,
                    3,
                    if alpha { 4 } else { 255 },
                    4,
                    5,
                    6,
                    if alpha { 7 } else { 255 }
                ]
            );
            assert!(decode(fmt, 5, &bytes[..7]).is_none());
            assert!(decode(fmt, 2, &bytes).is_none());
            assert!(decode(fmt, -5, &bytes).is_none());
            let request = request(fmt, false).unwrap();
            let pod = Pod::from_bytes(&request);
            assert!(matches_offer(pod, fmt, false));
            assert!(!matches_offer(pod, (pixel, 2, 1), false));
        }
    }

    #[test]
    fn grayscale_and_yuv_respect_stride_and_chroma_pairs() {
        let gray = (Video::GRAY8.as_raw(), 2, 2);
        assert_eq!(
            decode(gray, 3, &[0, 255, 77, 1, 42]).unwrap().as_raw(),
            &[
                0, 0, 0, 255, 255, 255, 255, 255, 1, 1, 1, 255, 42, 42, 42, 255
            ]
        );
        assert!(decode(gray, 3, &[0; 4]).is_none());
        assert!(matches_offer(
            Pod::from_bytes(&request(gray, false).unwrap()),
            gray,
            false
        ));
        for (pixel, bytes) in [
            (4, [81, 90, 145, 240, 77, 41, 240, 125, 110]),
            (5, [90, 81, 240, 145, 77, 240, 41, 110, 125]),
        ] {
            let fmt = (pixel, 2, 2);
            assert_eq!(
                decode(fmt, 5, &bytes).unwrap().as_raw(),
                &[
                    255, 0, 0, 255, 255, 74, 74, 255, 0, 0, 255, 255, 98, 98, 255, 255
                ]
            );
            assert!(decode(fmt, 3, &bytes).is_none());
            assert!(decode(fmt, 5, &bytes[..8]).is_none());
            assert!(decode((pixel, 3, 1), 8, &bytes).is_none());
            let mut pod = request(fmt, false).unwrap();
            assert!(matches_offer(Pod::from_bytes(&pod), fmt, false));
            // A backend may drop or override the requested matrix.
            let matrix = pod.len() - 8;
            for other in [0, spa::sys::SPA_VIDEO_COLOR_MATRIX_BT709] {
                pod[matrix..matrix + 4].copy_from_slice(&other.to_ne_bytes());
                assert!(!matches_offer(Pod::from_bytes(&pod), fmt, false));
            }
        }
    }

    #[test]
    fn planar_chroma_order_stride_and_plane_boundaries() {
        // The four 2x2 blocks are red, blue, black and white. Padding is poison.
        let top = [81, 81, 41, 41, 7, 7, 7, 7];
        let bottom = [16, 16, 235, 235, 7, 7, 7, 7];
        let u = [90, 240, 7, 7, 128, 128, 7, 7];
        let v = [240, 110, 7, 7, 128, 128, 7, 7];
        let neutral = [128, 128, 128, 128, 7, 7, 7, 7];
        for (pixel, a, b) in [
            (Video::I420, u, v),
            (Video::YV12, v, u),
            (Video::NV12, [90, 240, 240, 110, 7, 7, 7, 7], neutral),
            (Video::NV21, [240, 90, 110, 240, 7, 7, 7, 7], neutral),
        ] {
            let fmt = (pixel.as_raw(), 4, 4);
            let bytes = [top, top, bottom, bottom, a, b].concat();
            let frame = decode(fmt, 8, &bytes).unwrap();
            for (x, y, color) in frame.enumerate_pixels() {
                let expected = match (x < 2, y < 2) {
                    (true, true) => [255, 0, 0, 255],
                    (false, true) => [0, 0, 255, 255],
                    (true, false) => [0, 0, 0, 255],
                    (false, false) => [255; 4],
                };
                assert_eq!(color.0, expected, "{pixel:?} at {x},{y}");
            }
            for end in 0..bytes.len() {
                assert!(decode(fmt, 8, &bytes[..end]).is_none());
            }
            assert!(decode(fmt, 8, &[0; 49]).is_none());
            assert!(decode(fmt, 7, &[0; 42]).is_none());
            assert!(decode(fmt, 2, &[0; 12]).is_none());
            for stride in [-8, 0, i32::MAX - 1] {
                assert!(decode(fmt, stride, &bytes).is_none());
            }
            for odd in [(fmt.0, 3, 4), (fmt.0, 4, 3)] {
                assert!(!supported(odd, None, None));
                assert!(decode(odd, 8, &bytes).is_none());
            }
            assert!(matches_offer(
                Pod::from_bytes(&request(fmt, false).unwrap()),
                fmt,
                false
            ));
            assert!(!supported(fmt, Some(0), None));
            assert!(!supported(
                fmt,
                None,
                Some(spa::sys::SPA_VIDEO_COLOR_MATRIX_RGB)
            ));
        }
    }

    #[test]
    fn negotiated_colors_apply_to_packed_contiguous_and_split_planes() {
        for (range, matrix, expected) in [
            (LIMITED, BT601, [201, 98, 32, 255]),
            (FULL, BT601, [190, 99, 42, 255]),
            (LIMITED, BT709, [211, 104, 28, 255]),
            (FULL, BT709, [199, 105, 38, 255]),
            (LIMITED, BT2020, [205, 97, 27, 255]),
            (FULL, BT2020, [194, 99, 37, 255]),
        ] {
            let packed = Offer {
                range: Some(range),
                matrix: Some(matrix),
                ..test_offer((Video::YUY2.as_raw(), 2, 1), false)
            };
            let bytes = request_layout(packed).unwrap();
            let param = Pod::from_bytes(&bytes);
            assert!(matches_layout(param, packed));
            let mut changed = packed;
            changed.range = Some(if range == FULL { LIMITED } else { FULL });
            assert!(!matches_layout(param, changed));
            changed = packed;
            changed.matrix = Some(if matrix == BT601 { BT709 } else { BT601 });
            assert!(!matches_layout(param, changed));
            let planar = Offer {
                format: (Video::NV12.as_raw(), 2, 2),
                ..packed
            };
            for image in [
                decode_frame(packed, 4, &[120, 84, 120, 178]),
                decode_frame(planar, 2, &[120, 120, 120, 120, 84, 178]),
                planes::convert(planar, &[(2, &[120; 4]), (2, &[84, 178])]),
            ] {
                assert!(image.unwrap().pixels().all(|p| p.0 == expected));
            }
        }
    }

    #[test]
    #[ignore = "Run tests/assist-pipewire.sh --record with assist-webm and FFmpeg."]
    fn private_recording() {
        use crate::assist::record::stream::Recording;
        let socket = std::os::unix::net::UnixStream::connect(
            std::env::var("MAGE_TEST_PIPEWIRE_SOCKET").unwrap(),
        )
        .unwrap();
        let node = std::env::var("MAGE_TEST_PIPEWIRE_NODE")
            .unwrap()
            .parse()
            .unwrap();
        let format = std::env::var("MAGE_TEST_CLIP").unwrap();
        let mut clip = Recording::parse(&format!("{format} 2")).unwrap();
        crate::runtime::block_on(receive_continuous(
            socket.try_clone().unwrap().into(),
            node,
            socket.into(),
            clip.duration(),
            |frame| clip.push(frame).map(|_| PERIOD).map_err(anyhow::Error::msg),
        ))
        .unwrap();
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        let saving = Instant::now();
        let file = clip.finish(&root, Ok(()), &|_| true).unwrap();
        eprintln!("{format}: saved in {:?}", saving.elapsed());
        let decoded = crate::procs::command("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(file)
            .args([
                "-vf",
                "scale=1:1",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "-",
            ])
            .output()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(decoded.status.success(), "{:?}", decoded.stderr);
        eprintln!("{format}: {} decoded frames in 2s", decoded.stdout.len());
        assert!(
            decoded.stdout.len() >= 4,
            "Too few frames: {:?}",
            decoded.stdout
        );
        assert!(decoded.stdout.iter().any(|&v| v < 32));
        assert!(decoded.stdout.iter().any(|&v| v > 224));
    }

    #[test]
    #[ignore = "Run tests/assist-pipewire.sh with --observe."]
    fn private_observation() {
        let socket = std::os::unix::net::UnixStream::connect(
            std::env::var("MAGE_TEST_PIPEWIRE_SOCKET").unwrap(),
        )
        .unwrap();
        let node = std::env::var("MAGE_TEST_PIPEWIRE_NODE")
            .unwrap()
            .parse()
            .unwrap();
        let mut previous = None;
        let mut changes = 0;
        let mut observer = observe::Observer::default();
        let mut frames = 0;
        let start = Instant::now();
        crate::runtime::block_on(receive_continuous(
            socket.try_clone().unwrap().into(),
            node,
            socket.into(),
            Duration::from_secs(60),
            |image| {
                observer.accept(image, |frame, _| {
                    assert_eq!(frame.dimensions(), (1920, 1080));
                    let pixel = *frame.get_pixel(0, 0);
                    if previous.replace(pixel).is_some_and(|p| p != pixel) {
                        changes += 1;
                    }
                    frames += 1;
                    eprintln!("delivery_us={}", start.elapsed().as_micros());
                    Ok(())
                })
            },
        ))
        .unwrap();
        eprintln!("{frames} frames, {changes} changes");
        assert!(frames >= 1);
        if std::env::var("MAGE_TEST_OBSERVE").unwrap() == "black" {
            assert_eq!(frames, 1);
        }
        assert_eq!(
            changes > 0,
            std::env::var("MAGE_TEST_OBSERVE").unwrap() == "blink"
        );
    }

    #[test]
    #[ignore = "Run tests/assist-pipewire.sh with a private daemon."]
    fn private_frame_and_removal() {
        let path = std::env::var("MAGE_TEST_PIPEWIRE_SOCKET").unwrap();
        let node = std::env::var("MAGE_TEST_PIPEWIRE_NODE")
            .unwrap()
            .parse()
            .unwrap();
        let socket = std::os::unix::net::UnixStream::connect(&path).unwrap();
        let mut black = false;
        let mut white = false;
        let gray = std::env::var("MAGE_TEST_PIPEWIRE_FORMAT").unwrap() == "GRAY8";
        let peak = match std::env::var("MAGE_TEST_HDR").as_deref() {
            Ok("PQ") => 254,
            Ok("HLG") => 250,
            _ => 255,
        };
        let result = crate::runtime::block_on(receive_continuous(
            socket.try_clone().unwrap().into(),
            node,
            socket.into(),
            Duration::from_secs(5),
            |frame| {
                let rotated = std::env::var_os("MAGE_TEST_ROTATE").is_some();
                assert_eq!(
                    frame.dimensions(),
                    if rotated { (240, 320) } else { (320, 240) }
                );
                let reference = frame.get_pixel(0, 0).0;
                match reference {
                    [16, 16, 16, 255] if gray => black = true,
                    [235, 235, 235, 255] if gray => white = true,
                    [0, 0, 0, 255] if !gray => black = true,
                    [r, g, b, 255] if !gray && [r, g, b] == [peak; 3] => white = true,
                    _ => panic!("Unexpected reference color: {reference:?}"),
                }
                assert!(frame.pixels().all(|p| p.0 == reference));
                if black && white {
                    std::fs::write(format!("{path}.ready"), [])?;
                }
                Ok(PERIOD)
            },
        ));
        let correct = std::env::var_os("MAGE_TEST_WRONG_LINK").is_none();
        assert_eq!((black, white), (correct, correct), "{result:?}");
        assert!(result.unwrap_err().to_string().contains("source lost"));
    }
}
