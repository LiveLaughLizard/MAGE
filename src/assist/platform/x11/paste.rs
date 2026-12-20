//! XRes identifies the recipient, not whoever issued ConvertSelection. X11 lets
//! other clients nominate that window and read its properties. A transfer is
//! neither confidential nor proof that the application endorsed or used it.

use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        res::{ClientIdMask, ClientIdSpec, ClientIdValue, ConnectionExt as _},
        xproto::*,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

pub(super) struct Paste {
    conn: RustConnection,
    window: Window,
    focus: Window,
    client: u32,
    pid: u32,
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
    utf8_mime: Atom,
    used: bool,
}

// Only issue a fixed number of requests on this connection while grabbed.
// In particular, the lifecycle guard may need a reply on another connection.
pub(super) struct Grab<'a>(&'a RustConnection);

impl<'a> Grab<'a> {
    pub(super) fn acquire(conn: &'a RustConnection) -> Result<Self> {
        let grab = Self(conn);
        conn.grab_server()?.check()?;
        Ok(grab)
    }
}

impl Drop for Grab<'_> {
    fn drop(&mut self) {
        let _ = self.0.ungrab_server();
        let _ = self.0.flush();
    }
}

fn client_id(ids: &[ClientIdValue], pid: u32) -> Result<u32> {
    let [a, b] = ids else {
        bail!("XRes could not identify the local clipboard client");
    };
    let (xid, local) = if a.spec.mask == ClientIdMask::CLIENT_XID {
        (a, b)
    } else {
        (b, a)
    };
    ensure!(
        xid.spec.mask == ClientIdMask::CLIENT_XID
            && xid.spec.client != NONE
            && xid.spec.client == local.spec.client
            && local.spec.mask == ClientIdMask::LOCAL_CLIENT_PID
            && pid != 0
            && local.value == [pid],
        "clipboard client does not match the focused process"
    );
    Ok(xid.spec.client)
}

pub(super) fn client(conn: &RustConnection, window: Window, pid: u32) -> Result<u32> {
    ensure!(window > 1, "missing clipboard client window");
    let ids = conn
        .res_query_client_ids(&[ClientIdSpec {
            client: window,
            mask: ClientIdMask::CLIENT_XID | ClientIdMask::LOCAL_CLIENT_PID,
        }])?
        .reply()?;
    client_id(&ids.ids, pid)
}

impl Paste {
    pub(super) fn claim(
        parent: &RustConnection,
        focus: u32,
        pid: u32,
        display: Option<&str>,
    ) -> Result<Self> {
        let (conn, screen) = x11rb::connect(display)?;
        let window = conn.generate_id()?;
        conn.create_window(
            0,
            window,
            conn.setup().roots[screen].root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::default(),
        )?
        .check()?;

        // XIDs and root windows can coincide on different displays. Read a
        // fresh nonce back through the original connection without modifying it.
        let nonce = uuid::Uuid::new_v4();
        conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            nonce.as_bytes(),
        )?
        .check()?;
        let proof = parent
            .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 4)?
            .reply()?;
        ensure!(
            proof.value.as_slice() == nonce.as_bytes() && proof.bytes_after == 0,
            "clipboard connection is not on the original X server"
        );
        let version = conn.res_query_version(1, 2)?.reply()?;
        ensure!(
            (version.server_major, version.server_minor) >= (1, 2),
            "clipboard verification requires XRes 1.2"
        );
        // Refuse forwarded and network connections before grabbing the server.
        client(&conn, window, std::process::id())?;
        let atom =
            |name: &[u8]| -> Result<Atom> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
        let paste = Self {
            window,
            focus,
            client: client(&conn, focus, pid)?,
            pid,
            clipboard: atom(b"CLIPBOARD")?,
            targets: atom(b"TARGETS")?,
            utf8: atom(b"UTF8_STRING")?,
            utf8_mime: atom(b"text/plain;charset=utf-8")?,
            used: false,
            conn,
        };
        {
            let _grab = Grab::acquire(&paste.conn)?;
            paste.verify(NONE)?;
            paste
                .conn
                .set_selection_owner(window, paste.clipboard, CURRENT_TIME)?
                .check()?;
            paste.verify(window)?;
        }
        Ok(paste)
    }

    fn verify(&self, owner: Window) -> Result<()> {
        let selection = self.conn.get_selection_owner(self.clipboard)?;
        let focus = self.conn.get_input_focus()?;
        ensure!(
            selection.reply()?.owner == owner,
            "clipboard occupied or ownership changed"
        );
        ensure!(
            focus.reply()?.focus == self.focus
                && client(&self.conn, self.focus, self.pid)? == self.client,
            "paste focus changed"
        );
        Ok(())
    }

    // The caller dispatches the checked paste chord before serving any requests.
    pub(super) fn deliver(&mut self, text: &str, valid: impl Fn() -> Result<()>) -> Result<()> {
        ensure!(!self.used, "clipboard transfer already attempted");
        self.used = true;
        ensure!((1..=65536).contains(&text.len()), "invalid paste length");
        let deadline = Instant::now() + Duration::from_millis(700);
        // Toolkits can check available formats both on clipboard change and
        // again on Ctrl+V. Only the first UTF-8 data request can receive text.
        let mut advertisements = 0;
        loop {
            ensure!(Instant::now() < deadline, "paste request timed out");
            valid()?;
            let request = match self.conn.poll_for_event()? {
                Some(Event::SelectionRequest(r)) => r,
                Some(Event::MappingNotify(_)) => continue,
                Some(_) => bail!("unexpected clipboard event or ownership lost"),
                None => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            };
            ensure!(
                request.response_type == SELECTION_REQUEST_EVENT
                    && request.owner == self.window
                    && request.selection == self.clipboard
                    && (request.target == self.utf8
                        || request.target == self.utf8_mime
                        || (request.target == self.targets && advertisements < 4)),
                "unexpected clipboard request"
            );
            if request.property != request.target && request.property != self.clipboard {
                let name = self.conn.get_atom_name(request.property)?.reply()?.name;
                ensure!(
                    matches!(
                        name.as_slice(),
                        b"GDK_SELECTION" | b"_QT_SELECTION" | b"XSEL_DATA" | b"XCLIP_OUT"
                    ),
                    "unexpected clipboard transfer property"
                );
            }
            valid()?;
            self.respond(request, text, deadline)?;
            if request.target != self.targets {
                return Ok(());
            }
            advertisements += 1;
        }
    }

    fn respond(&self, r: SelectionRequestEvent, text: &str, deadline: Instant) -> Result<()> {
        let conn = &self.conn;
        let _grab = Grab::acquire(conn)?;
        self.verify(self.window)?;
        ensure!(
            client(conn, r.requestor, self.pid)? == self.client,
            "clipboard request is not from the focused client"
        );
        let property = conn
            .get_property(false, r.requestor, r.property, AtomEnum::ANY, 0, 0)?
            .reply()?;
        ensure!(property.type_ == NONE, "clipboard property already in use");
        ensure!(Instant::now() < deadline, "paste request timed out");
        if r.target == self.targets {
            conn.change_property32(
                PropMode::REPLACE,
                r.requestor,
                r.property,
                AtomEnum::ATOM,
                &[self.targets, self.utf8, self.utf8_mime],
            )?
        } else {
            conn.change_property8(
                PropMode::REPLACE,
                r.requestor,
                r.property,
                r.target,
                text.as_bytes(),
            )?
        }
        .check()?;
        conn.send_event(
            false,
            r.requestor,
            EventMask::NO_EVENT,
            SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: r.time,
                requestor: r.requestor,
                selection: r.selection,
                target: r.target,
                property: r.property,
            },
        )?
        .check()?;
        Ok(())
    }
}

impl Drop for Paste {
    fn drop(&mut self) {
        // Setting the owner to None could clear somebody else's new selection.
        if let Ok(cookie) = self.conn.destroy_window(self.window) {
            let _ = cookie.check();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xres_requires_both_records_for_the_same_local_client() {
        let mut ids = [
            ClientIdValue {
                spec: ClientIdSpec {
                    client: 0x200000,
                    mask: ClientIdMask::CLIENT_XID,
                },
                value: vec![],
            },
            ClientIdValue {
                spec: ClientIdSpec {
                    client: 0x200000,
                    mask: ClientIdMask::LOCAL_CLIENT_PID,
                },
                value: vec![123],
            },
        ];
        assert_eq!(client_id(&ids, 123).unwrap(), 0x200000);
        assert!(client_id(&ids[..1], 123).is_err());
        assert!(client_id(&ids, 124).is_err());
        ids.reverse();
        assert_eq!(client_id(&ids, 123).unwrap(), 0x200000);
        ids[0].spec.client = 0x400000;
        assert!(client_id(&ids, 123).is_err());
    }
}
