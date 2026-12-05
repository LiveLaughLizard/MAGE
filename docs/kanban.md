# Kanban (autokan)

MAGE includes autokan, a kanban with single sign-on, group-based roles, board agents
and GitHub, GitLab and Jira sync (its own guide: [crates/autokan/README.md](../crates/autokan/README.md)).

In the window, turn on **Kanban** in Settings (Appearance): a bar down the left side
switches between MAGE and the kanban. Teams, projects, boards and cards are all
there, drawn natively. Drag cards between columns, drag columns to reorder them, and
click a card to edit its title, labels, assignees, description (Markdown) and comments.
"Attach files…" adds images, videos and documents to a description or comment; images
show as previews, and clicking any attachment opens it.
"Send to agent" on a column starts a MAGE session in a new tab with its cards and the
column's instructions; the session works through them with the `kanban` tool, moving
cards and commenting as it goes. `/kanban` opens the kanban too. Admins get the Admin page (sign-in methods, roles, users, agent services and
Jira). By default the boards are this computer's own, used as the break glass account.
To share boards between several MAGE instances (on this computer or others), point
them all at one server: in Settings (Appearance), set **Kanban boards** to **A server**,
type its address (`https://kanban.example.com`, or `192.168.1.20:3000` on your network)
and Connect, then sign in from the kanban page, with a password, the directory (LDAP)
or single sign-on in the browser. The switch is immediate, and agents' `kanban` tool
uses the same server. **This computer** goes back to the local boards. The choice is
saved as `kanban_server` in your config file, which you can also set by hand (for
example `kanban_server = "https://kanban.example.com"`).

To share boards with other people, run the server:

```
mage kanban serve                         # http://localhost:3000 (AUTOKAN_* settings apply)
mage kanban serve --bind 0.0.0.0:3000 --public-url https://kanban.example.com
mage kanban reset-breakglass              # a new break glass password
```

Besides its web pages it serves a JSON API under `/api/v1` (sign in with
`POST /api/v1/login` or, for single sign-on, through the browser; then send the token as
`Authorization: Bearer`), which MAGE's own window uses.

Its data lives in MAGE's data directory under `kanban/` (or `AUTOKAN_DATA_DIR`), SQLite
unless `AUTOKAN_DATABASE_URL` names PostgreSQL, MySQL or SQL Server. The break glass
password is printed once, on first start. For a server, `deploy/kanban/` has a
distroless container image (`docker build -f deploy/kanban/Dockerfile .`), a Compose
file and a Helm chart; `just kanban` lists the recipes (run, mock servers, databases,
containers). Builds without `cloud` keep the kanban on this network: its single
sign-on, directory, Jira, GitHub, GitLab and model services must be on this computer
or the local network (private addresses, single-label names, `.internal`, `.local`
and the like), and anything else is refused. Builds without the `kanban` feature leave
autokan out; `kanban-saml` adds
SAML sign-in (it needs the libxml2 and xmlsec1 libraries, which the dev shell has).
