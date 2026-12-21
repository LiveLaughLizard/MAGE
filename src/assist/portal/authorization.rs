//! Temporary portal grants and display-binding checks. None authorize a send.
use ashpd::desktop::{
    PersistMode,
    remote_desktop::{DeviceType, RemoteDesktop},
    screencast::{CursorMode, Screencast, SourceType, Stream},
};
use futures::{FutureExt, StreamExt};
use std::{
    os::fd::{AsRawFd, OwnedFd},
    time::{Duration, Instant},
};

use super::super::check;
use super::preview::Preview;

pub(crate) fn stream(
    review: &dyn Fn(String) -> bool,
    progress: &dyn Fn(String) -> bool,
) -> Result<String, String> {
    check()?;
    let preview = Preview::configured()?;
    let classify = match std::env::var_os("MAGE_ASSIST_STREAM_VISION").as_deref() {
        None => false,
        Some(value) if value == "1" && cfg!(feature = "assist-ocr") => true,
        _ => {
            return Err(
                "Stream vision requires assist-ocr and MAGE_ASSIST_STREAM_VISION=1.".into(),
            );
        }
    };
    let mut prompt = preview.review();
    if classify {
        prompt.push_str(
            " Run the local classifier on significant changes to the original monitor pixels.",
        );
    }
    let started = Instant::now();
    if !review(prompt) || started.elapsed() > Duration::from_secs(30) {
        return Err("Review declined or expired.".into());
    }
    check()?;
    let mut frame = None;
    let mut observer = super::pixels::observe::Observer::default();
    #[cfg(feature = "assist-ocr")]
    let mut classifier = StreamClassifier::default();
    crate::runtime::block_on(share(preview.duration, |image| {
        #[cfg(feature = "assist-ocr")]
        classifier.poll(progress)?;
        observer.accept(image, |image, region| {
            #[cfg(feature = "assist-ocr")]
            if classify && let Some(region) = region {
                classifier.submit(image, region)?;
            }
            #[cfg(not(feature = "assist-ocr"))]
            let _ = region;
            let image = preview.render(image.clone()).map_err(anyhow::Error::msg)?;
            super::super::publish(&image).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(
                progress("Live Wayland preview. Stop to end sharing.".into()),
                "Viewer closed."
            );
            frame = Some(image);
            Ok(())
        })
    }))?;
    check()?;
    let frame = frame.ok_or("No frame received.")?;
    super::super::publish(&frame)?;
    Ok(preview.result(&frame))
}

#[cfg(feature = "assist-ocr")]
#[derive(Default)]
struct StreamClassifier {
    pending: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    started: Option<Instant>,
}

#[cfg(feature = "assist-ocr")]
impl StreamClassifier {
    fn submit(
        &mut self,
        image: &image::RgbaImage,
        (x, y, w, h): (u32, u32, u32, u32),
    ) -> anyhow::Result<()> {
        if self.pending.is_some()
            || self
                .started
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return Ok(());
        }
        let start = Instant::now();
        self.started = Some(start);
        let region = image::imageops::crop_imm(image, x, y, w, h).to_image();
        self.pending = Some(
            super::super::vision::start_classification(region, start)
                .map_err(anyhow::Error::msg)?,
        );
        Ok(())
    }

    fn poll(&mut self, progress: &dyn Fn(String) -> bool) -> anyhow::Result<()> {
        use std::sync::mpsc::TryRecvError;
        if let Some(rx) = &self.pending {
            let message = match rx.try_recv() {
                Ok(Ok(label)) => label,
                Err(TryRecvError::Empty) => return Ok(()),
                _ => "Local stream classification failed.".into(),
            };
            self.pending = None;
            anyhow::ensure!(
                progress(format!(
                    "Live Wayland preview. Recent change: {message} Stop to end sharing."
                )),
                "Viewer closed."
            );
        }
        Ok(())
    }
}

pub(crate) fn record(
    root: &std::path::Path,
    text: &str,
    review: &dyn Fn(String) -> bool,
    progress: &dyn Fn(String) -> bool,
) -> Result<String, String> {
    check()?;
    let mut clip = super::super::record::stream::Recording::parse(text)?;
    let started = Instant::now();
    if !review(clip.review()) || started.elapsed() > Duration::from_secs(30) {
        return Err("Review declined or expired.".into());
    }
    check()?;
    let duration = clip.duration();
    let closed = crate::runtime::block_on(share(duration, |image| {
        anyhow::ensure!(
            progress(format!(
                "Recording Wayland monitor for up to {}s. Stop to discard.",
                duration.as_secs()
            )),
            "Viewer closed."
        );
        clip.push(image)
            .map(|_| super::pixels::PERIOD)
            .map_err(anyhow::Error::msg)
    }));
    check()?;
    clip.finish(root, closed, progress)
}

// Never retain the probe's RemoteDesktop permission. A fresh ScreenCast
// session owns this selection, its revocation subscription and its remote.
async fn share(
    duration: Duration,
    deliver: impl FnMut(image::RgbaImage) -> anyhow::Result<Duration>,
) -> Result<(), String> {
    let (cast, session) = bounded(async {
        let cast = Screencast::new()
            .await
            .map_err(|_| "ScreenCast portal unavailable.")?;
        check()?;
        let session = cast
            .create_session()
            .await
            .map_err(|_| "Cannot create a ScreenCast session.")?;
        Ok((cast, session))
    })
    .await?;
    // Allow the full capture interval in addition to the portal setup budget.
    let outcome = bounded_for(PORTAL_TIMEOUT + duration, async {
        check()?;
        let closed = session
            .receive_closed()
            .await
            .map_err(|_| "Cannot monitor portal revocation.")?;
        while_open(closed, async {
            check()?;
            cast.select_sources(
                &session,
                CursorMode::Hidden,
                SourceType::Monitor.into(),
                false,
                None,
                PersistMode::DoNot,
            )
            .await
            .and_then(|request| request.response())
            .map_err(|_| "Portal monitor request declined or unavailable.")?;
            check()?;
            let grant = cast
                .start(&session, None)
                .await
                .and_then(|request| request.response())
                .map_err(|_| "Portal authorization declined or unavailable.")?;
            check()?;
            if grant.restore_token().is_some() {
                return Err("Expected temporary monitor permission only.".into());
            }
            let node = validate_monitor(grant.streams().iter().map(Monitor::from))?;
            let remote = cast
                .open_pipe_wire_remote(&session)
                .await
                .map_err(|_| "Cannot open the authorized PipeWire remote.")?;
            let socket = remote.try_clone().map_err(|_| "Cannot watch PipeWire.")?;
            super::pixels::receive_continuous(socket, node, remote, duration, deliver)
                .await
                .map_err(|error| {
                    check()
                        .err()
                        .unwrap_or_else(|| super::pixels::diagnostic(&error))
                })
        })
        .await
    })
    .await;
    // Drop the descriptor before closing, even on revocation, Stop or timeout.
    finish(outcome, session.close()).await
}

pub(super) async fn retain(
    remote: OwnedFd,
    mut check: impl FnMut() -> Result<(), String>,
    done: impl Future<Output = ()>,
) -> Result<(), String> {
    tokio::pin!(done);
    loop {
        check()?;
        let finished = tokio::select! {
            biased;
            _ = &mut done => true,
            _ = tokio::time::sleep(Duration::from_millis(8)) => false,
        };
        let mut fd = libc::pollfd {
            fd: remote.as_raw_fd(),
            events: libc::POLLRDHUP,
            revents: 0,
        };
        // SAFETY: One initialized pollfd borrows the live remote. Poll only
        // for hangup and errors; queued data is not evidence of a valid node.
        if unsafe { libc::poll(&mut fd, 1, 0) } != 0 {
            return Err("PipeWire remote disconnected or unavailable.".into());
        }
        if finished {
            return check();
        }
    }
}

pub(crate) fn probe(review: &dyn Fn(String) -> bool) -> Result<String, String> {
    check()?;
    let started = Instant::now();
    if !review(
        "Test Wayland permissions? Request temporary pointer control and sharing of one monitor, \
         check the PipeWire connection, then close without reading frames or sending input."
            .into(),
    ) || started.elapsed() > Duration::from_secs(30)
    {
        return Err("Review declined or expired.".into());
    }
    check()?;
    crate::runtime::block_on(negotiate(None))?;
    check()?;
    Ok(
        "The portal authorized one monitor and pointer control. Session closed. \
        The probe sends no input."
            .into(),
    )
}

const PORTAL_TIMEOUT: Duration = Duration::from_secs(60);

async fn bounded<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    bounded_for(PORTAL_TIMEOUT, work).await
}

async fn bounded_for<T>(
    timeout: Duration,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::pin!(work);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            biased;
            _ = &mut deadline => return Err("Portal request timed out.".into()),
            result = &mut work => return result,
            _ = tokio::time::sleep(Duration::from_millis(50)) => check()?,
        }
    }
}

type Point = (i32, i32);

fn point(text: &str) -> Result<Point, String> {
    let parse = |v: &str| v.parse::<u32>().ok().and_then(|n| i32::try_from(n).ok());
    let mut args = text.split_whitespace();
    match (
        args.next().and_then(parse),
        args.next().and_then(parse),
        args.next(),
    ) {
        (Some(x), Some(y), None) => Ok((x, y)),
        _ => Err("Use portal bind X Y with monitor-local logical coordinates.".into()),
    }
}

pub(crate) fn bind(text: &str, review: &dyn Fn(String) -> bool) -> Result<String, String> {
    let at = point(text)?;
    check()?;
    let start = Instant::now();
    if !review(
        "Test monitor binding with temporary sharing and pointer permission? No input will be sent. Focus the target within 2 seconds of selection.".into(),
    ) || start.elapsed() > Duration::from_secs(30)
    {
        return Err("Review declined or expired.".into());
    }
    check()?;
    crate::runtime::block_on(negotiate(Some((at, review))))?;
    Ok("Display and client verified. Input blocked: no atomic compositor delivery.".into())
}

async fn handoff() -> Result<(), String> {
    tokio::time::sleep(Duration::from_secs(2)).await;
    check()
}

async fn negotiate(motion: Option<(Point, &dyn Fn(String) -> bool)>) -> Result<(), String> {
    let (remote, cast, session) = bounded(async {
        let remote = RemoteDesktop::new()
            .await
            .map_err(|_| "RemoteDesktop portal unavailable.")?;
        let cast = Screencast::new()
            .await
            .map_err(|_| "ScreenCast portal unavailable.")?;
        let session = remote
            .create_session()
            .await
            .map_err(|_| "Cannot create a RemoteDesktop session.")?;
        Ok((remote, cast, session))
    })
    .await?;

    // ashpd shares its bus connection. Dropping the proxy does not revoke
    // permission, so close even on cancellation, rejection or timeout.
    let authorize = async {
        check()?;
        remote
            .select_devices(
                &session,
                DeviceType::Pointer.into(),
                None,
                PersistMode::DoNot,
            )
            .await
            .and_then(|request| request.response())
            .map_err(|_| "Portal pointer request declined or unavailable.")?;
        check()?;
        cast.select_sources(
            &session,
            CursorMode::Hidden,
            SourceType::Monitor.into(),
            false,
            None,
            PersistMode::DoNot,
        )
        .await
        .and_then(|request| request.response())
        .map_err(|_| "Portal monitor request declined or unavailable.")?;
        check()?;
        let grant = remote
            .start(&session, None)
            .await
            .and_then(|request| request.response())
            .map_err(|_| "Portal authorization declined or unavailable.")?;
        check()?;
        let streams = grant.streams().unwrap_or_default();
        validate(
            grant.devices() == DeviceType::Pointer,
            grant.restore_token(),
            streams.iter().map(Monitor::from),
        )?;
        // Node numbers are scoped to the granted remote. Never look one up
        // on the default PipeWire connection or reuse it across sessions.
        let connection = cast
            .open_pipe_wire_remote(&session)
            .await
            .map_err(|_| "Cannot open the authorized PipeWire remote.")?;
        if let Some((at, review)) = motion {
            let monitor = Monitor::from(&streams[0]);
            let (origin, size) = monitor.bounds(at)?;
            let node = monitor.node;
            let capture = |fd: OwnedFd| async move {
                let socket = fd.try_clone().map_err(|_| "Cannot watch PipeWire.")?;
                super::pixels::receive_reviewed(socket, node, fd)
                    .await
                    .map_err(|_| "No verified monitor frame.")
            };
            handoff().await?;
            let target = super::guard::snapshot(origin, size, at)
                .await
                .map_err(|e| e.to_string())?;
            let before = capture(connection).await?;
            super::super::publish(&before.1)?;
            check()?;
            let started = Instant::now();
            if !review(format!(
                "Recheck ({}, {}) on the sole {}×{} monitor, {}? No input will be sent. Return to this window within 2 seconds and stay idle.",
                at.0,
                at.1,
                size.0,
                size.1,
                target.description()
            )) || started.elapsed() > Duration::from_secs(30)
            {
                return Err("Review declined or expired.".into());
            }
            // Yield to the outer Closed subscription after the blocking review.
            handoff().await?;
            let verify = async {
                let fd = cast.open_pipe_wire_remote(&session).await?;
                anyhow::ensure!(
                    before == capture(fd).await.map_err(anyhow::Error::msg)?,
                    "Monitor source or visible content changed."
                );
                // Give a pending revocation priority even on a ready frame.
                tokio::task::yield_now().await;
                Ok(())
            };
            super::guard::bound(origin, size, at, &target, verify)
                .await
                .map_err(|e| e.to_string())?;
            check()?;
            if started.elapsed() > Duration::from_secs(30) {
                return Err("Review expired.".into());
            }
        }
        check()
    };
    let outcome = bounded(async {
        check()?;
        let closed = session
            .receive_closed()
            .await
            .map_err(|_| "Cannot monitor portal revocation.")?;
        while_open(closed, authorize).await
    })
    .await;
    finish(outcome, session.close()).await
}

async fn while_open(
    closed: impl futures::Stream<Item = ()>,
    work: impl Future<Output = Result<(), String>>,
) -> Result<(), String> {
    tokio::pin!(closed);
    let revoked = || Err("Portal permission revoked or connection lost.".into());
    tokio::select! {
        biased;
        // A lost subscription is no more trustworthy than a Closed signal.
        _ = closed.next() => revoked(),
        result = work => {
            // The last poll of work can itself make a revocation observable.
            // Do not report success if the subscription is now closed or lost.
            if closed.next().now_or_never().is_some() {
                revoked()
            } else {
                result
            }
        },
    }
}

async fn finish<E>(
    outcome: Result<(), String>,
    close: impl Future<Output = Result<(), E>>,
) -> Result<(), String> {
    if !matches!(
        tokio::time::timeout(Duration::from_secs(5), close).await,
        Ok(Ok(()))
    ) {
        return Err("Cannot confirm portal closure. Stop sharing in your desktop controls.".into());
    }
    outcome
}

#[derive(Clone, Copy)]
struct Monitor {
    source: Option<SourceType>,
    node: u32,
    origin: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
}

impl From<&Stream> for Monitor {
    fn from(stream: &Stream) -> Self {
        Self {
            source: stream.source_type(),
            node: stream.pipe_wire_node_id(),
            origin: stream.position(),
            size: stream.size(),
        }
    }
}

impl Monitor {
    fn bounds(self, at: Point) -> Result<(Point, Point), String> {
        validate_monitor(std::iter::once(self))?;
        let size = self.size.unwrap();
        if !(0..size.0).contains(&at.0) || !(0..size.1).contains(&at.1) {
            return Err("Point outside the selected monitor.".into());
        }
        Ok((self.origin.unwrap(), size))
    }
}

fn validate(
    pointer_only: bool,
    restore_token: Option<&str>,
    streams: impl Iterator<Item = Monitor>,
) -> Result<(), String> {
    if !pointer_only || restore_token.is_some() {
        return Err("Expected temporary pointer permission only.".into());
    }
    validate_monitor(streams).map(|_| ())
}

fn validate_monitor(mut streams: impl Iterator<Item = Monitor>) -> Result<u32, String> {
    let Some(Monitor {
        source: Some(SourceType::Monitor),
        node,
        origin: Some((x, y)),
        size: Some((width, height)),
    }) = streams.next()
    else {
        return Err("Expected an identified monitor with compositor geometry.".into());
    };
    // Logical bounds are not screenshot pixels or proof of focus.
    if streams.next().is_some()
        || matches!(node, 0 | u32::MAX)
        || width <= 0
        || height <= 0
        || x.checked_add(width).is_none()
        || y.checked_add(height).is_none()
    {
        return Err("Invalid or ambiguous portal monitor stream.".into());
    }
    Ok(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "assist-ocr")]
    #[test]
    fn stream_classifier_drops_work_while_busy_and_during_cooldown() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut classifier = StreamClassifier {
            pending: Some(rx),
            started: None,
        };
        let frame = image::RgbaImage::new(64, 64);
        classifier.submit(&frame, (0, 0, 64, 64)).unwrap();
        assert!(classifier.started.is_none());
        tx.send(Ok("editor".into())).unwrap();
        classifier.poll(&|msg| msg.contains("editor")).unwrap();
        classifier.started = Some(Instant::now());
        classifier.submit(&frame, (0, 0, 64, 64)).unwrap();
        assert!(classifier.pending.is_none());
    }

    #[test]
    fn declined_recording_never_opens_a_stream() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let result = record(
            &root,
            "2",
            &|summary| {
                assert!(summary.contains("2s") && summary.contains("GIF"));
                false
            },
            &|_| panic!("A declined recording cannot deliver frames."),
        );
        assert_eq!(result.unwrap_err(), "Review declined or expired.");
        assert!(!root.exists());
    }
    use std::{io::Read, os::unix::net::UnixStream};

    #[test]
    fn motion_uses_half_open_monitor_local_logical_coordinates() {
        for text in ["-1 1", "0 1.5", "1 2 3", "2147483648 1", "1", "0 0 click"] {
            assert!(point(text).is_err());
        }
        let display = Monitor {
            origin: Some((-1920, 80)),
            size: Some((1920, 1080)),
            node: 9,
            ..MONITOR
        };
        for x in [-1, 0, 1919, 1920] {
            for y in [-1, 0, 1079, 1080] {
                let reference = image::RgbaImage::new(1920, 1080);
                assert_eq!(
                    display.bounds((x, y)).is_ok(),
                    reference.get_pixel_checked(x as u32, y as u32).is_some()
                );
            }
        }
    }

    fn assert_closed(mut peer: UnixStream) {
        peer.set_nonblocking(true).unwrap();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn retained_remote_closes_on_completion_stop_and_disconnect() {
        crate::runtime::block_on(async {
            for stopped in [false, true] {
                let (remote, peer) = UnixStream::pair().unwrap();
                let mut first = true;
                let result = retain(
                    remote.into(),
                    || {
                        if std::mem::take(&mut first) || !stopped {
                            Ok(())
                        } else {
                            Err("Stopped.".into())
                        }
                    },
                    async {},
                )
                .await;
                assert_eq!(result.is_err(), stopped);
                assert_closed(peer);
            }

            let (remote, peer) = UnixStream::pair().unwrap();
            drop(peer);
            assert!(retain(remote.into(), || Ok(()), async {}).await.is_err());
        });
    }

    #[test]
    fn revocation_during_retention_drops_remote_before_session_close() {
        crate::runtime::block_on(async {
            let (remote, peer) = UnixStream::pair().unwrap();
            let (notify, closed) = futures::channel::oneshot::channel();
            let holding = retain(remote.into(), || Ok(()), async {
                notify.send(()).unwrap();
                std::future::pending().await
            });
            let result = while_open(closed.map(|_| ()).into_stream(), holding).await;
            assert_eq!(
                result,
                Err("Portal permission revoked or connection lost.".into())
            );
            let closed = finish(result, async {
                assert_closed(peer);
                Ok::<_, ()>(())
            })
            .await;
            assert!(closed.is_err());
        });
    }

    const MONITOR: Monitor = Monitor {
        source: Some(SourceType::Monitor),
        node: 41,
        origin: Some((-1920, 0)),
        size: Some((1920, 1080)),
    };

    #[test]
    fn only_accepts_the_requested_permissions() {
        assert!(validate(true, None, [MONITOR].into_iter()).is_ok());
        assert!(validate(false, None, [MONITOR].into_iter()).is_err());
        assert!(validate(true, Some("token"), [MONITOR].into_iter()).is_err());
        assert!(validate(true, None, [].into_iter()).is_err());
        assert!(validate(true, None, [MONITOR, MONITOR].into_iter()).is_err());
    }

    #[test]
    fn rejects_unbound_or_invalid_streams() {
        let rejects = |stream| assert!(validate(true, None, [stream].into_iter()).is_err());
        for source in [None, Some(SourceType::Window)] {
            rejects(Monitor { source, ..MONITOR });
        }
        for node in [0, u32::MAX] {
            rejects(Monitor { node, ..MONITOR });
        }
        for origin in [None, Some((i32::MAX, 0)), Some((0, i32::MAX))] {
            rejects(Monitor { origin, ..MONITOR });
        }
        for size in [None, Some((0, 1)), Some((1, -1))] {
            rejects(Monitor { size, ..MONITOR });
        }
    }

    #[tokio::test]
    async fn revocation_or_disconnect_wins_over_ready_work() {
        use futures::stream;
        let ready = || std::future::ready(Ok(()));
        assert!(while_open(stream::iter([()]), ready()).await.is_err());
        assert!(while_open(stream::empty(), ready()).await.is_err());
        assert!(while_open(stream::pending(), ready()).await.is_ok());
    }

    #[tokio::test]
    async fn revocation_during_the_last_poll_invalidates_success() {
        for signal in [true, false] {
            let (sender, closed) = futures::channel::mpsc::unbounded();
            let work = async move {
                if signal {
                    sender.unbounded_send(()).unwrap();
                }
                drop(sender);
                Ok(())
            };
            assert!(while_open(closed, work).await.is_err());
        }
    }

    #[tokio::test]
    async fn cleanup_runs_after_failure_and_unconfirmed_closure_overrides_success() {
        let mut closed = false;
        let stopped = Err("Stopped.".to_owned());
        let result = finish(stopped.clone(), async {
            closed = true;
            Ok::<_, ()>(())
        })
        .await;
        assert!(closed);
        assert_eq!(result, stopped);
        assert!(finish(Ok(()), async { Err(()) }).await.is_err());
    }
}
