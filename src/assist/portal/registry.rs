//! Check the portal's source and keep watching it on the stream's own core.
use anyhow::{Context, Result, ensure};
use pipewire::{
    core::CoreRc,
    main_loop::MainLoopRc,
    node::{Node, NodeState},
    permissions::PermissionFlags,
    proxy::ProxyT,
    spa::{param::ParamType, utils::dict::DictRef},
    types::ObjectType,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    os::{fd::OwnedFd, unix::net::UnixStream},
    rc::Rc,
    time::Duration,
};

mod format;
use super::pixels::CaptureFailure;

fn video_serial(props: Option<&DictRef>) -> Result<u64> {
    let props = props.context("missing source properties")?;
    ensure!(props.len() <= 256);
    let mut class = None;
    let mut serial = None;
    for (key, value) in props.iter_cstr() {
        let value = value.to_str()?;
        match key.to_str()? {
            "media.class" => ensure!(class.replace(value).is_none()),
            "object.serial" => ensure!(serial.replace(value.parse::<u64>()?).is_none()),
            _ => {}
        }
    }
    // KWin exports the portal-selected monitor as an output stream.
    ensure!(matches!(
        class,
        Some("Video/Source" | "Stream/Output/Video")
    ));
    serial.filter(|v| *v > 0).context("missing node serial")
}

struct Link {
    id: u32,
    input: u32,
    output: u32,
    removed: bool,
}

#[derive(Default)]
struct Links {
    stream: Option<u32>,
    entries: Vec<Link>,
}

impl Links {
    fn add(&mut self, id: u32, props: Option<&DictRef>) -> Result<()> {
        let props = props.context("missing link properties")?;
        ensure!(props.len() <= 256 && self.entries.len() < 1024);
        let endpoint =
            |name| -> Result<u32> { Ok(props.get(name).context("missing endpoint")?.parse()?) };
        self.entries.push(Link {
            id,
            input: endpoint("link.input.node")?,
            output: endpoint("link.output.node")?,
            removed: false,
        });
        Ok(())
    }

    fn remove(&mut self, id: u32) {
        // Remember even short-lived links that disappeared before the first
        // process callback. An intervening retarget must not look like success.
        for link in &mut self.entries {
            if link.id == id {
                link.removed = true;
            }
        }
    }

    fn linked(&mut self, source: u32, stream: u32) -> Result<bool> {
        if stream == u32::MAX && self.stream.is_none() {
            return Ok(false);
        }
        ensure!(stream != source && *self.stream.get_or_insert(stream) == stream);
        let mut incoming = self.entries.iter().filter(|link| link.input == stream);
        let Some(link) = incoming.next() else {
            return Ok(false);
        };
        ensure!(!link.removed && link.output == source && incoming.next().is_none());
        Ok(true)
    }
}

#[derive(Default)]
struct Watch {
    failure: OnceCell<&'static str>,
    negotiation: RefCell<format::Negotiation>,
    links: RefCell<Links>,
}

impl Watch {
    fn fail(&self, reason: &'static str) {
        let _ = self.failure.set(reason);
    }

    fn check(&self) -> Result<()> {
        if let Some(reason) = self.failure.get() {
            return Err(CaptureFailure(reason).into());
        }
        Ok(())
    }

    async fn sync(&self, core: &CoreRc, main: &MainLoopRc) -> Result<()> {
        let seq = core.sync(0)?;
        let done = Rc::new(Cell::new(false));
        let completed = done.clone();
        let _listener = core
            .add_listener_local()
            .done(move |id, reply| {
                if id == 0 && reply == seq {
                    completed.set(true);
                }
            })
            .register();
        loop {
            ensure!(main.loop_().iterate(Duration::ZERO) >= 0);
            self.check()?;
            if done.get() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

// The portal grants the selected node but not the session manager's link
// globals. Only observe registry metadata on the second connection.
pub(super) fn observer(portal: &OwnedFd) -> Result<OwnedFd> {
    let portal = UnixStream::from(portal.try_clone()?);
    let socket = UnixStream::connect_addr(&portal.peer_addr()?)?;
    ensure!(super::guard::peer(&portal)? == super::guard::peer(&socket)?);
    Ok(socket.into())
}

pub(super) async fn watch(
    core: &CoreRc,
    observer: &CoreRc,
    main: &MainLoopRc,
    node: u32,
) -> Result<(
    u64,
    super::pixels::Offer,
    impl Fn(u32) -> Result<bool> + use<>,
)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let state = Rc::new(Watch::default());
    let errors = state.clone();
    let core_listener = core
        .add_listener_local()
        .error(move |_, _, _, _| errors.fail("core error"))
        .register();
    let registry = core.get_registry_rc()?;
    let found = Rc::new(OnceCell::new());
    let target = found.clone();
    let listed = state.clone();
    let removed = state.clone();
    let errors = state.clone();
    let observer_listener = observer
        .add_listener_local()
        .error(move |_, _, _, _| errors.fail("link observer disconnected"))
        .register();
    let graph = observer.get_registry_rc()?;
    let observed = Rc::new(OnceCell::new());
    let identity = observed.clone();
    let graph_listener = graph
        .add_listener_local()
        .global(move |global| {
            if global.id == node
                && global.type_ == ObjectType::Node
                && let Ok(serial) = video_serial(global.props)
            {
                let _ = identity.set(serial);
            }
            if global.type_ == ObjectType::Link
                && listed
                    .links
                    .borrow_mut()
                    .add(global.id, global.props)
                    .is_err()
            {
                listed.fail("invalid link");
            }
        })
        .global_remove(move |id| {
            removed.links.borrow_mut().remove(id);
            if id == node || removed.links.borrow().stream == Some(id) {
                removed.fail("observed node removed");
            }
        })
        .register();
    let listed = state.clone();
    let removed = state.clone();
    let registry_listener = registry
        .add_listener_local()
        .global(move |global| {
            if global.id != node {
                return;
            }
            if global.type_ == ObjectType::Node
                && global.version >= 3
                && global.permissions.contains(PermissionFlags::R)
                && let Ok(serial) = video_serial(global.props)
                && target.set((global.to_owned(), serial)).is_ok()
            {
                return;
            }
            listed.fail("invalid registry entry");
        })
        .global_remove(move |id| {
            if id == node {
                removed.fail("source removed");
            } else if removed.links.borrow().stream == Some(id) {
                removed.fail("stream removed");
            }
        })
        .register();
    tokio::time::timeout_at(deadline, state.sync(core, main)).await??;
    let (global, serial) = found.get().context(CaptureFailure("source not listed"))?;
    tokio::time::timeout_at(deadline, state.sync(observer, main)).await??;
    ensure!(
        observed.get() == Some(serial),
        CaptureFailure("the link observer could not match the selected source")
    );
    let serial = *serial;
    let source: Node = registry.bind(global)?;
    let bound = state.clone();
    let lost = state.clone();
    let proxy_listener = source
        .upcast_ref()
        .add_listener_local()
        .bound(move |id| {
            if id != node || bound.negotiation.borrow_mut().bind().is_err() {
                bound.fail("incorrect node binding");
            }
        })
        .removed(move || lost.fail("proxy removed"))
        .register();
    let info = state.clone();
    let params = state.clone();
    let node_listener = source
        .add_listener_local()
        .info(move |event| {
            if event.id() != node
                || matches!(event.state(), NodeState::Error(_))
                || video_serial(event.props()).ok() != Some(serial)
            {
                info.fail("invalid node identity or state");
            } else {
                info.negotiation.borrow_mut().identified = true;
            }
        })
        .param(move |_seq, id, index, next, pod| {
            // Native transports can replace the request sequence. This proxy
            // issues a single query and never subscribes to parameter changes.
            if id != ParamType::EnumFormat
                || pod.is_none_or(|pod| {
                    params
                        .negotiation
                        .borrow_mut()
                        .offer(index, next, pod.as_bytes())
                        .is_err()
                })
            {
                params.fail("invalid format offer");
            }
        })
        .register();
    source.enum_params(
        format::QUERY,
        Some(ParamType::EnumFormat),
        0,
        format::MAX_OFFERS,
    );
    tokio::time::timeout_at(deadline, state.sync(core, main)).await??;
    let selected = state
        .negotiation
        .borrow()
        .selected()
        .context(CaptureFailure("no compatible video format"))?;
    // Streaming changes node state. Only the lifetime listeners are needed now.
    drop(node_listener);
    let keep_alive = (
        graph_listener,
        graph,
        observer_listener,
        proxy_listener,
        source,
        registry_listener,
        registry,
        core_listener,
    );
    Ok((serial, selected, move |stream| {
        let _ = &keep_alive;
        state.check()?;
        state.links.borrow_mut().linked(node, stream)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::Shutdown, os::unix::net::UnixStream};

    #[test]
    fn observer_never_falls_back_to_an_unrelated_default_server() {
        let (portal, _server) = UnixStream::pair().unwrap();
        assert!(observer(&portal.into()).is_err());
    }

    #[test]
    fn requires_one_unbroken_link_from_the_reviewed_source() {
        let mut props = pipewire::properties::PropertiesBox::new();
        props.insert("link.input.node", "51");
        props.insert("link.output.node", "42");
        let mut links = Links::default();
        assert!(!links.linked(42, u32::MAX).unwrap());
        assert!(!links.linked(42, 51).unwrap());
        links.add(80, Some(props.dict())).unwrap();
        assert!(links.linked(42, 51).unwrap());
        assert!(links.linked(41, 51).is_err());
        assert!(links.linked(42, 52).is_err());
        links.remove(80);
        assert!(links.linked(42, 51).is_err());
        links.add(81, Some(props.dict())).unwrap();
        assert!(links.linked(42, 51).is_err());
        let mut multiple = Links::default();
        multiple.add(80, Some(props.dict())).unwrap();
        multiple.add(81, Some(props.dict())).unwrap();
        assert!(multiple.linked(42, 51).is_err());
    }

    #[test]
    fn only_identified_video_sources_are_accepted() {
        let mut props = pipewire::properties::PropertiesBox::new();
        props.insert("media.class", "Video/Source");
        assert!(video_serial(Some(props.dict())).is_err());
        props.insert("object.serial", "0");
        assert!(video_serial(Some(props.dict())).is_err());
        props.insert("object.serial", "123");
        assert_eq!(video_serial(Some(props.dict())).unwrap(), 123);
        props.insert("media.class", "Stream/Output/Video");
        assert_eq!(video_serial(Some(props.dict())).unwrap(), 123);
        props.insert("media.class", "Stream/Input/Video");
        assert!(video_serial(Some(props.dict())).is_err());
        props.insert("media.class", "Audio/Source");
        assert!(video_serial(Some(props.dict())).is_err());
    }

    #[tokio::test]
    async fn rejects_unconfirmed_registry_and_unexpected_descriptors() {
        pipewire::init();
        let main = MainLoopRc::new(None).unwrap();
        let context = pipewire::context::ContextRc::new(&main, None).unwrap();
        // A bare Done, removal, incomplete global or missing descriptor cannot
        // establish a video source, even if the peer uses the expected ID.
        for packet in [
            &[
                0u32, 0x01000028, 0, 0, 32, 14, 4, 4, 0, 0, 4, 4, 0x40000003, 0,
            ][..],
            &[2, 0x01000018, 0, 0, 16, 14, 4, 4, 42, 0],
            &[2, 24, 0, 0, 16, 14, 4, 4, 42, 0],
            &[0, 8, 0, 1],
        ] {
            let (socket, mut peer) = UnixStream::pair().unwrap();
            let core = context.connect_fd_rc(socket.into(), None).unwrap();
            let bytes: Vec<_> = packet.iter().copied().flat_map(u32::to_ne_bytes).collect();
            peer.write_all(&bytes).unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            assert!(watch(&core, &core, &main, 42).await.is_err());
        }
    }
}
