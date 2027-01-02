# Desktops: VNC and RDP

This page is for someone adding a graphical desktop to Salsa as a target: a Windows machine over
RDP, or a Linux desktop, a Mac or a VM's screen over VNC. It says what each kind of target takes,
what the host must offer, what works and what doesn't, and how the keyboard, the clipboard and
sound behave. [Running Salsa](guides/operator.md#desktops-vnc-and-rdp-targets) walks through
adding a first desktop; [Using Salsa](guides/user.md) describes the session's buttons and menus.

Once a desktop is a target, people open it in the browser, others can watch it through a join
link, every session is recorded ([Recordings](recordings.md#recordings)), and agents can see and
drive it ([Agents on desktops](agent-reference.md#agents-on-desktops)).

| | VNC | RDP |
|---|---|---|
| Hosts | x11vnc, TigerVNC, QEMU, macOS Screen Sharing, and other RFB 3.3–3.8 servers | Windows Server 2016–2025, GNOME Remote Desktop, xrdp |
| Login | none, a VNC password, or a macOS account | Kerberos, NTLM, or TLS alone (xrdp); vaulted, or typed by the person |
| Encrypted to the host | only with VeNCrypt's X.509 TLS | always (TLS, the certificate pinned) |
| Clipboard | text | text, HTML and images |
| Sound | no | yes |
| Follows the window's size | where the server allows it | yes |

## VNC desktops

**Add one** with its address and, if the server asks for a password, a vault secret that holds it:

```sh
salsa target add desk1 --kind vnc --host 10.0.0.5 --port 5900 --password-ref desk1-vnc --role ops
printf '%s\n' "$VNC_PASS" | salsa secret set desk1-vnc --target desk1
```

| Flag | |
|---|---|
| `--host`, `--port` | The VNC server. Or `--url wss://…` for one behind a WebSocket ([WebSocket targets](server-reference.md#websocket-targets-and-sandboxes), [Proxmox consoles](homelab.md#proxmox-consoles)), or `--client` for a computer that dials out with the Salsa client ([Running Salsa](guides/operator.md#desktops-vnc-and-rdp-targets)) |
| `--password-ref NAME` | The vault secret with the password. VNC authentication uses only its first 8 bytes. Without it, the target connects only to a server that asks for none |
| `--user USER` | A macOS account (1–63 bytes), for Screen Sharing. Needs `--password-ref` |
| `--cert-sha256 HEX` | The SHA-256 of the server's certificate: the target then connects only over VeNCrypt's X.509 TLS, and only to that certificate |
| `--cert-ca FILE` | In place of the pin: the PEM certificate of the CA that signed the server's (`-` for stdin), or `webpki` for the public CAs |
| `--role`, `--tag`, `--group` | Who may use it, the tags the agent policy reads, and its folder, as for any target |
| `--clipboard…` | The clipboard's policy ([Keyboard and clipboard](#keyboard-and-clipboard)) |

The SSH flags (`--host-key`, `--host-ca`, `--max-sessions`, `--sudo-path`, `--osc52`,
`--osc8-scheme`) are refused.

**A Mac.** Turn on Screen Sharing in System Settings → General → Sharing, and give the target a
macOS account with `--user alice` and its password as the `--password-ref` secret.

**Over TLS.** Plain VNC is unencrypted, and its authentication is a DES challenge and response:
the leg from Salsa to the server carries the screen and every keystroke in the clear. Keep that
leg on a network you trust (the host's loopback with x11vnc's `-localhost`, or a private
segment), or run the server with a certificate and pin it. With TigerVNC:

```sh
Xvnc :1 -SecurityTypes X509Vnc -X509Cert /etc/vnc/cert.pem -X509Key /etc/vnc/key.pem -PasswordFile ~/.vnc/passwd
salsa target add desk2 --kind vnc --host 10.0.0.8 --port 5901 --password-ref desk2-vnc \
  --cert-sha256 "$(openssl x509 -in /etc/vnc/cert.pem -outform der | sha256sum | cut -d' ' -f1)"
```

A pinned target never falls back to a connection without TLS, and a certificate that doesn't
match fails the open with `certificate_mismatch`, which names the SHA-256 the server presented.
With `--cert-ca`, the server's certificate must chain to that CA and carry the target's `--host`
in its subject alternative names; a renewed certificate from the same CA needs no change.

**Server notes.**

- **x11vnc:** start it with `-add_keysyms`, or characters its X keyboard has no key for (`é` on
  a US layout, composed text) don't arrive. Its clipboard is Latin-1. It keeps its screen's size.
- **TigerVNC (Xvnc):** resizes to the browser's window, and its clipboard is UTF-8. Its default
  security types include anonymous TLS (TLSVnc), which Salsa refuses: Salsa takes VncAuth beside
  it, or X509Vnc when you pin.
- **QEMU:** takes physical keys, so set the guest's keyboard layout to yours.

**What works:**
- RFB 3.8, and the older 3.7 and 3.3;
- no authentication, VNC authentication, and Apple Remote Desktop authentication (macOS Screen
  Sharing); VeNCrypt's X.509 TLS (X509None, X509Vnc and X509Plain), pinned or by a CA;
- the Raw, CopyRect, ZRLE and Tight encodings (Tight's lossless forms, and Tight's JPEG for a page
  opened with `?egress=passthrough` on Salsa's own LAN), the server's cursor shape, and a server
  that resizes its desktop;
- the desktop sized to the browser's window, where the server takes ExtendedDesktopSize
  (TigerVNC does; x11vnc and a server sharing a real screen keep their size);
- the keyboard, composed text, the mouse and its wheel, and the clipboard as text
  ([Keyboard and clipboard](#keyboard-and-clipboard));
- joining, resuming after a dropped connection, and recording.

**What doesn't yet:** VeNCrypt's anonymous TLS and its Plain type without TLS (both refused as
`target_unsupported`), Apple's newer security types (33 and 36), sound (RFB carries none), and a
scale for the desktop's own text on a HiDPI screen. Jobs and files (`salsa exec`, an agent's
`shell_run`, `fs_read` and `fs_write`) need an ssh target.

### Video (V)

By default a desktop reaches the browser as **AV1 video**, which the browser decodes with
WebCodecs. Salsa calls this egress **V**; the session's **Details** show it as `Picture: V`. When
the screen stops changing, what changed is sent again at a finer quality until text is sharp.

- **Browsers:** Chrome, Edge and Firefox decode AV1. Safari does only on a device with a hardware
  AV1 decoder (Apple's M3 and later, iPhone 15 Pro and later). A browser without AV1 gets a VNC
  desktop as lossless rectangles, and an RDP desktop as passthrough ([RDP desktops](#rdp-desktops)),
  or as stills when it only watches one.
- **Exact pixels:** add `?egress=rects` to the app's address (`https://HOST/app/?egress=rects`)
  and each VNC desktop opened from that page comes as lossless rectangles instead
  (`Picture: Lossless rectangles`). It costs more bytes on a busy screen. RDP desktops have no
  rects. `?egress=v` asks for V.
- **Size and bitrate:** V goes up to 3840 × 2160 (a larger desktop is scaled down), at 8 Mbps for
  1920 × 1080, in proportion to the area, from 1 to 16 Mbps.
- **Watchers** (a join link, your other tabs) share one encoder of their own, at up to
  1920 × 1080 and 30 frames a second, so they never slow the person at the keyboard. A watcher
  sees a still at once and moving video within about 2 s; one on a slow link gets fewer frames,
  then stills (`Picture: V (catching up)`).
- **Stills alone:** add `&egress=stills` to a join link for a dashboard or a weak device: a JPEG
  at most twice a second (`Picture: Stills`).
- **Cost on the server:** two more sandboxed processes per desktop session
  ([Sandboxes, uids and cgroups](server-reference.md#sandboxes-uids-and-cgroups)); an NVIDIA GPU can
  take the encoding ([GPU encoding](server-reference.md#gpu-encoding)).

**Licensing.** The builds Salsa ships encode AV1 with libaom (BSD 2-Clause, with the Alliance for
Open Media Patent License 1.0; both texts are in `NOTICE`) and contain no H.264 encoder or
decoder. An H.264 encoder and decoder of Salsa's own exist only in a build made with the cargo
feature `h264`, for an operator who has settled the H.264 licensing question for themselves. This
states what ships; it is not legal advice.

## RDP desktops

**Add one** with its address, its account, and the SHA-256 of its TLS certificate. A standalone
Windows machine's local account logs in with NTLM:

```sh
salsa target add win1 --kind rdp --host 10.0.0.6 --port 3389 --user alice --password-ref win1-pw \
  --auth ntlm --cert-sha256 0123…cdef --role ops
printf '%s\n' "$RDP_PASS" | salsa secret set win1-pw --target win1
```

| Flag | |
|---|---|
| `--host`, `--port` | The RDP server (its usual port is 3389) |
| `--cert-sha256 HEX` | Required: the SHA-256 of the server's TLS certificate (of its DER), 64 hex digits, with or without colons. Nothing of the login leaves Salsa until the certificate matches, and nothing is trusted on first use |
| `--user`, `--password-ref` | The account and the vault secret with its password; not with `--credentials prompt` |
| `--auth kerberos\|ntlm\|tls` | How it logs in; `kerberos` is the default ([RDP credentials](#rdp-credentials)) |
| `--realm`, `--kdc`, `--kdc-cert-sha256`, `--spn-host` | A Kerberos target's realm and KDC |
| `--credentials vault\|prompt` | Whose account: the vault's, or the person's own, typed as the session opens |
| `--logon restricted-admin\|delegate` | Whether the host receives the password |
| `--audio on\|off` | Whether sessions take the host's sound ([Sound](#sound)); `on` by default |
| `--class full\|lean` | `lean` runs a person's session with no server-side picture until someone joins to watch ([A host's own H.264](#a-hosts-own-h264)); `full` by default |
| `--session-host HOST[:PORT]=SHA256` | For an RD Connection Broker ([below](#an-rds-farm-behind-a-broker)) |
| `--role`, `--tag`, `--group`, `--clipboard…` | As for a VNC target |

**Finding the pin.** In the app, the target form's **Fetch the certificate from the host** shows
the certificate the host presents, and **Pin this certificate** fills the field. From a shell,
add the target with 64 zeros as its pin and probe it: the probe stops at the certificate, before
anything of the login is sent.

```sh
salsa target add win1 --kind rdp … --cert-sha256 "$(printf '%064d' 0)"
salsa rdp probe win1 --seconds 1
# salsa rdp probe: certificate_mismatch: the RDP server's certificate isn't the target's pin: it presented 9f2c…41ab
```

Check the value against the host before you pin it (`salsa target add … --replace`). On Windows,
PowerShell 7 prints it with
`(Get-ChildItem 'Cert:\LocalMachine\Remote Desktop').GetCertHashString('SHA256')`. Windows renews
its self-signed RDP certificate from time to time, and the pin must follow it.

**Tested hosts,** each measured against the host itself:

| Host | GFX | Text profile | Video profile | A re-advertise (`salsa rdp probe --epoch`) | Notes |
|---|---|---|---|---|---|
| Windows Server 2016 (14393) | 10.2 | works: ClearCodec, Progressive, a few uncompressed rects | works: AVC444 with the AVC group policy; without it, no H.264 | no answer | |
| Windows Server 2019 (17763) | 10.6 | works | works: AVC444v2 with the group policy | confirmed, no reset | |
| Windows Server 2022 (20348) | 10.6 | works | works: AVC444v2 with the group policy; with a GPU's encoder (NVENC) the picture fails | confirmed, no reset | |
| Windows Server 2025 (26100) | 10.7 | works | works: AVC444v2 with the group policy | confirmed, no reset | |
| GNOME Remote Desktop 46.3 | 10.7 | works: Progressive | works: Progressive (no H.264 without a GPU) | resets in-channel when asked as Video | ignores the display scale |
| xrdp 0.9 | — | works with `--auth tls`, served as V | — | — | has no NLA and draws without the graphics pipeline; tried by hand, not measured as the others were |

Every Windows Server sends 11 frames unacknowledged, then waits for the acks (GNOME 6). Desktop
Windows 10 and 11 and KDE's KRDP haven't been run: probe a host before you rely on it.

**How the picture arrives.** When the browser has WebGL2 and WebAssembly SIMD (current Chrome,
Edge and Firefox on a desktop) and is near Salsa on the network, the host's own codec payloads go
to the browser, which decodes them (`Picture: Passthrough` in the Details): exact pixels, at the
cost of some CPU on the person's machine. Further away, in any other browser, and for everyone
who joins to watch, the desktop comes as [V](#video-v).

A page that lost its passthrough picture (a tab hidden for over 60 s, a connection that came
back late) continues on V, and returns to passthrough when the host's graphics start afresh.
Windows doesn't restart them when asked, so Salsa reconnects to the host instead (the picture
holds for a second or more, and keys typed meanwhile are dropped), and only for a target probed
once with `salsa rdp probe NAME --epoch`. Otherwise the page stays on V until the desktop is
closed and opened again.

**What ends a session:** a host without NLA, unless the target is `--auth tls`
(`target_unsupported`); a certificate that isn't the pin
(`certificate_mismatch`); a refused login (`auth_failed`); a graphics command or payload that
fails Salsa's checks (`target_protocol`, `display_failed`); a codec payload over 16 MiB
(`target_unsupported`). Drive, printer and smart-card redirection are not built.

### RDP credentials

- **Kerberos is the default,** for a host in an Active Directory domain. Name the realm
  (`--realm`) and the KDC (`--kdc`): `tcp://HOST[:PORT]` (port 88 by default), or a KDC proxy,
  `https://HOST[:PORT]/PATH`, with its certificate's SHA-256 (`--kdc-cert-sha256`). The service
  is `TERMSRV/<name>`, so a target whose `--host` is an address gives the host's DNS name as
  `--spn-host`. The user is `USER` or `USER@REALM`. Kerberos refuses a clock more than 5 minutes
  off: keep Salsa's clock in sync with the domain's.
- **NTLM is an opt-in,** `--auth ntlm`, for a standalone host's local account or GNOME Remote
  Desktop. It takes no realm or KDC; its user is `USER`, `DOMAIN\USER` or `USER@DOMAIN`. It is
  never a fallback: a Kerberos target whose KDC is down fails (`target_unreachable`).
- **TLS alone is an opt-in,** `--auth tls`, for a host without NLA such as xrdp. Salsa checks
  the host's certificate against the pin, then sends the account for the host's own logon. A
  wrong password fails the open with `auth_failed`, as elsewhere.
- **The person's own account:** `--credentials prompt` takes no `--user` or `--password-ref`.
  The page asks for a user and a password before the host is dialed. A wrong password ends the
  open. Agents can't open such a target.
- **Restricted Admin** (`--logon restricted-admin`) sends the host no password, so a vaulted
  domain password never leaves Salsa. It is the default for vaulted Kerberos accounts. The
  account must be an administrator on the host, and the host must allow it
  (`HKLM\System\CurrentControlSet\Control\Lsa\DisableRestrictedAdmin` = 0). `--logon delegate`
  sends the password, for single sign-on inside the session; it is the default for a person's
  own account and for NTLM targets, and the only logon of a `tls` target.

A domain member reached by its address, through the domain controller's KDC proxy:

```sh
salsa target add member --kind rdp --host 10.0.1.20 --port 3389 --spn-host member.corp.example \
  --realm CORP.EXAMPLE --kdc https://dc.corp.example/KdcProxy --kdc-cert-sha256 "$KPIN" \
  --user pat --password-ref pat-pw --cert-sha256 "$MPIN" --role ops
```

A failed Kerberos login is `auth_failed`, with the Kerberos error's name
(`KDC_ERR_PREAUTH_FAILED` for a wrong password, `KDC_ERR_S_PRINCIPAL_UNKNOWN` for a wrong
`--spn-host`).

### An RDS farm behind a broker

Add the RD Connection Broker as the target, and list the session hosts its redirect may send a
session to, each by the DNS name the broker gives it and the SHA-256 of its own certificate:

```sh
salsa target add farm --kind rdp --host broker.corp.example --port 3389 \
  --user 'CORP\svc-salsa' --password-ref farm-pw --auth ntlm \
  --cert-sha256 BROKER_SHA256 \
  --session-host rdsh1.corp.example=RDSH1_SHA256 \
  --session-host rdsh2.corp.example:3389=RDSH2_SHA256
```

A redirect to a host that isn't listed, or to a bare address, ends the open, and so does a
session host whose certificate isn't its pin. `salsa rdp probe` doesn't follow a redirect: probe
each session host as a target of its own.

### A host's own H.264

A Windows Server with the `AVC444ModePreferred` group policy can encode its whole screen as
H.264, which costs far fewer bytes than its other codecs on video. The builds Salsa ships have no
H.264 decoder, so Salsa can only relay such a stream to the opener's browser. To use it, add the
target with `--class lean` and probe it once with `salsa rdp probe NAME --profile video --epoch`.
A lean session has no picture on the server: nobody can join it to watch. Every other session
asks the host for no H.264.

### Display size and HiDPI

- An RDP desktop is sized to the session's space in device pixels, with the screen's scale: on a
  HiDPI screen Windows draws its UI at 200%, and text is sharp. It follows the window a moment
  after a resize ends. The Details read, for example, `Display: 2560 × 1600 at 200%`.
- A VNC desktop follows in CSS pixels, with no scale, where the server takes a new size.
- A host that can't resize keeps its size, and the page fits or scrolls it (the Session menu's
  **Zoom**).
- The page asks for at most 3840 × 2160 pixels.
- Only the page that opened the session sizes the desktop. A watcher's window doesn't, and an
  agent's desktop keeps the size its observations use.

### Probing a host

`salsa rdp probe NAME` checks an rdp target before people meet it. It logs in as the target's
account, watches the host's graphics for a few seconds without sending any input, and writes a
report and a picture of the desktop. It reads the state directory itself, so the server needn't
be running, and is audited as `target.probed`. It takes vaulted NTLM and `tls` targets only, not
a Kerberos or a prompt target.

```sh
salsa rdp probe win1 --out win1-probe
# win1 (10.0.0.6:3389): GFX 10.7, desktop 1024x768
# frames: 161 (at most 23 in a second)
# codecs: clearcodec 97 (375560 bytes), progressive 311 (877515 bytes)
# profile: text
# commands: cache_to_surface 2980, delete_encoding_context 311, solid_fill 2, surface_to_cache 1041, surface_to_surface 2
# ended: time
# files: win1-probe/report.json, win1-probe/desktop.png
```

That is Windows Server 2025. It exits 0 when `ended` is `time`; otherwise it exits 1
with `salsa rdp probe: ENDED: DETAIL`, and the report is written all the same.

| Flag | |
|---|---|
| `--seconds N` | How long to watch: 1–600, default 10 |
| `--size WxH` | The desktop to ask for, default `1024x768` |
| `--out DIR` | Where `report.json` and `desktop.png` go, default `rdp-probe-NAME` |
| `--profile text\|video` | `video` allows the host to send H.264. With the group policy, Server 2025 then prints `codecs: avc444v2 169 (525682 bytes)` and `h264: avc1.4d401f, 169 views (2 IDR)` |
| `--epoch` | Ask the host once to restart its graphics, and store what it did for the target's sessions. Server 2025 prints `epoch: no in-channel reset (10.7 confirmed, then drawing went on)` |
| `--window` | Measure how many frames the host sends unacknowledged: `window: 11 frames unacknowledged, then the host waited, resumed in 47 ms`. Not with `--epoch` |
| `--record` | Also write the host's graphics stream to `gfx.sgfx`. It holds what was on the screen: keep it as you would a screenshot |
| `--json` | Print the report on stdout instead of the summary |

| `ended` | It means |
|---|---|
| `time` | It watched for `--seconds`: the host's graphics are relayed and decoded |
| `closed`, `signed_in_elsewhere` | The host closed the connection, or the account signed in from somewhere else (Windows gives an account one desktop at a time) |
| `certificate_mismatch` | The certificate isn't the pin; the detail holds the SHA-256 it presented |
| `auth_failed` | The host refused the user or the vaulted password |
| `target_unreachable`, `target_closed`, `target_unsupported`, `target_protocol` | It failed before graphics: no connection within 10 s, the host closed it, it offers no NLA, or its connection sequence broke |
| `unsupported`, `protocol`, `display` | The host sent something Salsa doesn't relay, refuses, or can't decode. The detail names it; on a Windows host this is worth reporting |

`report.json` holds the same and more, among it:

| Field | |
|---|---|
| `gfx.caps`, `gfx.avc` | The pipeline's version the host confirmed (`10.2` to `10.7`), and whether it allows H.264 |
| `gfx.commands` | The drawing commands seen: `solid_fill`, `surface_to_surface`, `surface_to_cache`, `cache_to_surface`, `evict_cache`, `delete_encoding_context` and `map_surface_to_scaled_output` |
| `epoch`, `window` | What `--epoch` and `--window` found; null without them |

## Keyboard and clipboard

**Typing on a VNC desktop.** A key goes as the character it types, so your own keyboard layout
decides what arrives. Text from an IME, an emoji picker or a dead key is typed one character at
a time. On a server that also takes physical keys (QEMU, and TigerVNC run with `-RawKeyboard`)
the server's layout decides instead: set it to yours.

**Typing on an RDP desktop.** **Keyboard layout** in the app's **Preferences** chooses between
two modes; a change applies to the next session.

| Mode | What it sends | When |
|---|---|---|
| Physical | The physical keys; the host's layout turns them into characters. The session connects with your layout, so Windows loads it | **Automatic (detect the layout)** in Chrome and Edge, when the layout is one of the eight below; or a layout you choose |
| Translated | Characters: Salsa presses each one's key in the US layout, or sends it as Unicode | **Translated (any layout)**; Automatic in Firefox and Safari, on a Mac, and on any other layout; a session you join or take over |

- **The eight layouts:** English (US), English (UK), German, French, Spanish, Italian, Swedish
  and Japanese (JIS).
- **Windows keeps a session's layout.** A Windows session that is still logged on keeps the
  layout it logged on with, whatever the next page asks for. After changing the mode, the layout
  or the browser, sign the Windows session out and open the desktop again; otherwise translated
  mode can mistype (German's `z` as `y`).
- The Details show the mode: `Keyboard: Physical, German` or `Keyboard: Translated`.
- **Cmd as Ctrl** in Preferences (on by default on a Mac) sends Cmd as Control, so Cmd+C and
  Cmd+V do on the desktop what they do on the Mac.
- Caps Lock, Num Lock and Scroll Lock follow yours on RDP, and on a VNC server that reports its
  keyboard's lights (QEMU, TigerVNC).
- Keys the browser keeps (Ctrl+Alt+Del, the Windows key, Alt+Tab) are in the Session menu:
  [Using Salsa](guides/user.md).

**The clipboard.** Paste with the browser's own keys (Ctrl+V, Cmd+V, Shift+Insert): the page
sends your clipboard to the desktop first, then the keystroke. What the desktop copies reaches
your clipboard; where the browser refuses the write, a notice offers **Copy it here**.

- **RDP** carries text, HTML and images, both ways. Salsa strips pasted HTML of anything that
  fetches or acts (scripts, `file:` links, network paths, styles with a URL).
- **VNC** carries text only: UTF-8 with a server that has the Extended Clipboard (TigerVNC),
  Latin-1 otherwise (x11vnc: other characters arrive as `?`). TigerVNC drops a paste of 262,144
  bytes or more unless it runs with a larger `-MaxCutText`.
- Only the person in control of a session sends or receives; a watcher sees neither.

**The policy is per target** (`vnc` and `rdp` only):

| Flag | | Default |
|---|---|---|
| `--clipboard both\|to-remote\|from-remote\|off` | Which directions carry anything | `both` |
| `--clipboard-formats text\|text-html\|text-image\|text-html-image` | Which formats cross | `text-html-image` |
| `--clipboard-max-bytes N` | The most UTF-8 bytes of one transfer's text, and of its HTML: 1–1,048,576 | 1,048,576 |
| `--clipboard-max-image-bytes N` | The most bytes of one image, as a PNG: 1–8,388,608 | 8,388,608 |

A format that is over its limit, or that the target doesn't take, is left out and the rest
crosses; a notice says so ("Left out the image: it is too large for this target"). A transfer
with nothing left is blocked ("Blocked: this target doesn't accept pasted text").

**Files** have two flags of their own, which the clipboard's don't govern:

| Flag | | Default |
|---|---|---|
| `--files both\|upload\|download\|off` | Which directions people may move files in, whatever way they go | The directions of `--clipboard` |
| `--files-via TARGET` | An `ssh` target whose SFTP shows this desktop's folders and moves its files: as a rule the same computer's | none |

```sh
salsa target add --name lab-vm --kind ssh --host 10.0.0.7 --port 22 --user alice --host-key SHA256:…
salsa target add --name lab-desk --kind vnc --host 10.0.0.7 --port 5900 --files-via lab-vm
```

Salsa logs in to `lab-vm` beside the desktop when its folders are first used, with that target's
certificate or password and its pinned host key, and asks it for SFTP alone. Whoever may use
`lab-desk` moves files there as `alice`, with no right to open `lab-vm`, in the directions that
`--files` of both targets allow. While a desktop names it, `lab-vm` can't be removed.

**Every transfer is in the audit log:** `clipboard.transferred` with its direction, formats and
size, and `clipboard.blocked` with the reason. Neither holds the content: each holds an HMAC of
it under a key of your installation's own. Holding a leaked text, find the transfers that carried
it with `salsa audit clipboard FILE` (`-` for stdin; mind a trailing newline:
`printf '%s' TEXT | salsa audit clipboard -`).

**A DLP webhook** can decide each transfer, both ways, after the target's own policy:

```toml
[dlp]
url = "https://dlp.example.com/salsa/clipboard"   # https only
ca_file = "dlp-ca.pem"   # optional: certificates trusted besides the public CAs
timeout_ms = 2000        # optional: 100–10000, 2000 by default
send = "content"         # optional: "content", or "digest" for each format's SHA-256 and size alone
```

Salsa POSTs each transfer as JSON (`direction`, `session`, `target`, `person`, and for each of
`formats` its `format`, `bytes`, `sha256` and, with `send = "content"`, its `content` or
`content_base64`) and lets it cross only on a 2xx answer with `{"allow": true}`.
Anything else refuses it, including an error or no answer within `timeout_ms`: the clipboard
fails closed, the person sees "Blocked: the data-loss check didn't allow this paste" (or "copy"),
and the audit log has a `clipboard.blocked` entry with the reason `dlp`. Keys typed after a paste
wait for the decision, so a slow webhook is felt as lag after each paste.

The webhook is asked about a desktop's files too, before the first byte moves: `"kind": "files"`,
with `direction`, `way` (`folder`, `clipboard`, `drive` or `link`), `session`, `target`, `person`,
`count`, and `files`, the `name` and `bytes` of up to 1,000 of them (`bytes` is `null` where the size
isn't known). It never gets their content. A refusal, an error or a timeout stops the transfer
from starting, and the audit log has it as `file.transferred`, `refused`.

## Sound

An RDP desktop's sound plays in the browser. A VNC desktop has none.

- **What is sent:** Opus at 96 kbit/s, made by Salsa from the host's PCM. When the host offers
  AAC (Windows Server 2025 does) and the browser that opens the desktop decodes it (Chrome, Edge
  and Safari), the host's AAC is passed on as it is.
- **Mute:** **Mute sound** in the Session menu silences the page; the host keeps playing.
  Preferences' **Sound in new desktops** says whether a new desktop starts muted. A watcher hears
  the sound too.
- **Turning it off for a target:** `salsa target add … --audio off` (**Sound** in the target's
  form). No session then takes the host's sound, and the Session menu has no Mute.
- **Agents' sessions** take no sound.
- **Recordings hold the sound,** and the player plays it in step with the picture, at 1× to 8×.
