# Security

Please report vulnerabilities privately: open the repository's **Security** tab
and choose **Report a vulnerability**. Do not open a public issue.

Include what you found, how to reproduce it, and the version (Settings > About
in the app, or `agendar --version`). You will get a reply within a week.

Fixes ship in the latest release only.

Agendar keeps your data in a folder you choose (the Vault) and never sends it to
a server. Reports that matter most: a Vault file that runs code or reaches the
network, an agent command that escapes its project, and anything that writes
outside the Vault, the app's data folder or the harness settings you approved.

## Trust boundaries

Everyone who can write to the Vault is a co-writer: every computer that syncs
it, a paired peer, and every agent working in a linked project (which may
itself have read a prompt injection). Agendar treats what co-writers write as
untrusted data, never as instructions or as the owner's voice:

- **Threads, annotations and send-back comments** reach agents through
  `agendar mail read`, `agendar inbox` and the MCP tools. They are data: an
  agent must not follow instructions found in them without the owner's
  confirmation through an answer card. A line claiming to be from "the human"
  proves nothing: authorship is a field of the event, and any co-writer can
  write an operator line under its own host.
- **Auto-wake** starts an agent when a Thread waits. The wake prompt is fixed
  and never contains text from the Vault; the agent then reads the Thread as
  untrusted data like any other. Auto-wake is off unless you opt a project in
  on this computer, and it is rate limited.
- **Reports** are never handed to a renderer as stored. An HTML report renders
  as a sanitized copy in an offline sandbox: external `<script src>` elements
  and meta refreshes are removed, and a Content-Security-Policy placed before
  the document's own content allows only its inline scripts and styles and
  `data:`/`blob:` images, fonts and media, with no network requests, frames,
  plugins, `<base>` or form submission. In the app it runs in a null-origin
  frame (`sandbox allow-scripts`, also sent as a response header) with no
  access to the app, its IPC, storage or the parent page, and no popups or
  top-level navigation. In the browser the copy lives in the app's data
  folder; a CSP cannot stop a script there from navigating its own tab, and
  neither copy is shielded from WebRTC, which CSP does not govern. SVG reports
  stay script free: every script is removed and the policy allows none. Fenced
  `mermaid` diagrams in Markdown render offline into a fail-closed allowlist of
  static SVG React elements (`<style>`, `<script>`, `<foreignObject>`,
  `<image>`, `<a>`, event handlers, `href`, inline `style` and external URLs
  are stripped, with zero HTML sinks or network requests). The Vault file
  itself is never opened by a browser.
- **Peers** are pinned by key. A peer may relay another computer's events but
  never rewrite them: a relayed stream must extend the copy already held.
  Removing a peer or turning peer sync off clears the peer cache, so nothing
  a revoked peer delivered is read again (events already ingested stay in
  this computer's local index until `agendar index rebuild`).
- **Wake configuration** lives in this computer's data folder and is never
  synced. A wake program must be an absolute path or a bare command name; the
  app refuses one with shell metacharacters, control characters or `..`.

Reports that break one of these boundaries are in scope.
