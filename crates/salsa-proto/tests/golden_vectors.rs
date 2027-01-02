//! The shared golden vectors in `testdata/swp/vectors.json`. The TypeScript port runs the same
//! cases (`web/packages/client/src/swp/vectors.test.ts`).

use salsa_proto::DecodeError;
use salsa_proto::audio::AudioMessage;
use salsa_proto::channel::{Message, decode_message};
use salsa_proto::clipboard::ClipboardMessage;
use salsa_proto::control::{
    AuthAnswer, AuthPrompt, Challenge, ClientMode, Closed, ControlMessage, Hello, Open, Proof,
    Welcome,
};
use salsa_proto::cursor::CursorMessage;
use salsa_proto::display::DisplayMessage;
use salsa_proto::feedback::FeedbackMessage;
use salsa_proto::files::{self, FilesMessage};
use salsa_proto::frame::{Frame, Reassembler, decode_frames};
use salsa_proto::input::InputMessage;
use salsa_proto::terminal::{Notice, TerminalMessage};
use salsa_proto::video::{VideoColor, VideoMessage};
use serde_json::{Value, json};

const VECTORS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/swp/vectors.json"
));

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2), "odd-length hex {s:?}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn frame_json(f: &Frame) -> Value {
    json!({"channel": f.channel, "flags": f.flags, "payload": hex(&f.payload)})
}

fn message_json(m: &Message) -> Value {
    match m {
        Message::Control(m) => control_json(m),
        Message::Terminal(m) => terminal_json(m),
        Message::Input(m) => input_json(m),
        Message::Feedback(m) => feedback_json(m),
        Message::Cursor(m) => cursor_json(m),
        Message::Clipboard(m) => clipboard_json(m),
        Message::Display(m) => display_json(m),
        Message::Video(m) => video_json(m),
        Message::Audio(m) => audio_json(m),
    }
}

fn files_json(m: &FilesMessage) -> Value {
    let mut v = match m {
        FilesMessage::Copied {
            offer,
            way,
            count,
            names,
            bytes,
        } => json!({"offer": offer, "way": way, "count": count, "names": names, "bytes": bytes}),
        FilesMessage::Gone { offer } => json!({"offer": offer}),
        FilesMessage::Wanted {
            transfer,
            file,
            offset,
            until,
        } => json!({"transfer": transfer, "file": file, "offset": offset, "until": until}),
        FilesMessage::Transfer {
            transfer,
            state,
            bytes,
            size,
            code,
        } => json!({
            "transfer": transfer, "state": state, "bytes": bytes, "size": size, "code": code,
        }),
        FilesMessage::Changed => json!({}),
        FilesMessage::Notice { name, text } => json!({"name": name, "text": text}),
    };
    // An absent optional field is left out.
    v.as_object_mut().unwrap().retain(|_, v| !v.is_null());
    v
}

fn audio_json(m: &AudioMessage) -> Value {
    let mut v = match m {
        AudioMessage::OpusFrame(f) => {
            let mut v = json!({"seq": f.seq, "opus": hex(&f.opus)});
            if let Some(red) = &f.red {
                v["red"] = json!(hex(red));
            }
            v
        }
        AudioMessage::AacFrame(f) => {
            json!({"seq": f.seq, "aac": hex(&f.aac), "config": hex(&f.config)})
        }
    };
    v["type"] = json!(m.name());
    v
}

fn notice_json(n: &Notice) -> Value {
    let mut v = json!({"kind": n.kind, "action": n.action.as_str(), "count": n.count});
    if let Some(detail) = &n.detail {
        v["detail"] = json!(detail);
    }
    v
}

fn input_json(m: &InputMessage) -> Value {
    let mut v = match m {
        InputMessage::Pointer(p) => {
            let mut v = json!({"x": p.x, "y": p.y, "buttons": p.buttons});
            if let Some(wheel) = p.wheel {
                v["wheel"] = json!(wheel.as_u64());
            }
            if let Some(seq) = p.seq {
                v["seq"] = json!(seq);
            }
            if let Some((dx, dy)) = p.relative {
                v["dx"] = json!(dx);
                v["dy"] = json!(dy);
            }
            v
        }
        InputMessage::KeySym { keysym, down, code } => {
            let mut v = json!({"keysym": keysym, "down": down});
            if let Some(code) = code {
                v["code"] = json!(code);
            }
            v
        }
        InputMessage::Scancode { code, down } => json!({"code": code, "down": down}),
        InputMessage::Notice(n) => notice_json(n),
        InputMessage::Sync { locks } => json!({"locks": locks}),
        InputMessage::Resize {
            width,
            height,
            scale,
        } => json!({"width": width, "height": height, "scale": scale}),
    };
    v["type"] = json!(m.name());
    v
}

fn feedback_json(m: &FeedbackMessage) -> Value {
    let mut v = match m {
        FeedbackMessage::Presented { frame } => json!({"frame": frame}),
        FeedbackMessage::Received { frame, held_ms } => {
            let mut v = json!({"frame": frame});
            if let Some(ms) = held_ms {
                v["held_ms"] = json!(ms);
            }
            v
        }
        FeedbackMessage::Visibility { state } => json!({"state": state.as_str()}),
        FeedbackMessage::Lost => json!({}),
        FeedbackMessage::AudioDelay { ms } => json!({"ms": ms}),
        FeedbackMessage::VideoReceived { frame, at_us } => {
            json!({"frame": frame, "at_us": at_us})
        }
        FeedbackMessage::FollowAlong { on } => json!({"on": on}),
        FeedbackMessage::VideoLate { frame, ms } => json!({"frame": frame, "ms": ms}),
    };
    v["type"] = json!(m.name());
    v
}

fn cursor_json(m: &CursorMessage) -> Value {
    let mut v = match m {
        CursorMessage::CursorShape(s) => json!({
            "width": s.width,
            "height": s.height,
            "hot_x": s.hot_x,
            "hot_y": s.hot_y,
            "pixels": hex(&s.pixels),
        }),
        CursorMessage::CursorPosition { x, y } => json!({"x": x, "y": y}),
        CursorMessage::Act(a) => {
            let mut v = json!({"kind": a.kind.as_str()});
            if let Some((x, y)) = a.at {
                v["x"] = json!(x);
                v["y"] = json!(y);
            }
            if let Some(b) = a.button {
                v["button"] = json!(b);
            }
            if let Some(c) = a.count {
                v["count"] = json!(c);
            }
            if let Some(path) = &a.path {
                v["path"] = json!(path.iter().flat_map(|&(x, y)| [x, y]).collect::<Vec<_>>());
            }
            if let Some(dx) = a.dx {
                v["dx"] = json!(dx);
            }
            if let Some(dy) = a.dy {
                v["dy"] = json!(dy);
            }
            if let Some(k) = &a.keys {
                v["keys"] = json!(k);
            }
            v
        }
    };
    v["type"] = json!(m.name());
    v
}

fn clipboard_json(m: &ClipboardMessage) -> Value {
    let mut v = match m {
        ClipboardMessage::Text { text } => json!({"text": text}),
        ClipboardMessage::Rich { text, html, png } => {
            let mut v = json!({});
            if let Some(text) = text {
                v["text"] = json!(text);
            }
            if let Some(html) = html {
                v["html"] = json!(html);
            }
            if let Some(png) = png {
                v["png"] = json!(hex(png));
            }
            v
        }
    };
    v["type"] = json!(m.name());
    v
}

fn display_json(m: &DisplayMessage) -> Value {
    let mut v = match m {
        DisplayMessage::Epoch { epoch, reason } => {
            json!({"epoch": epoch, "reason": reason.as_str()})
        }
        DisplayMessage::CreateSurface {
            surface,
            width,
            height,
        } => json!({"surface": surface, "width": width, "height": height}),
        DisplayMessage::Codec(c) => json!({
            "surface": c.surface,
            "codec": c.codec,
            "x": c.x,
            "y": c.y,
            "width": c.width,
            "height": c.height,
            "payload": hex(&c.payload),
        }),
        DisplayMessage::SurfaceToSurface {
            source,
            rect,
            destination,
            points,
        } => json!({
            "source": source,
            "rect": rect,
            "destination": destination,
            "points": points,
        }),
        DisplayMessage::FrameBegin { frame } | DisplayMessage::FrameEnd { frame } => {
            json!({"frame": frame})
        }
        DisplayMessage::Layout { width, height } => json!({"width": width, "height": height}),
        DisplayMessage::DeleteSurface { surface } => json!({"surface": surface}),
        DisplayMessage::MapSurfaceToOutput { surface, x, y } => {
            json!({"surface": surface, "x": x, "y": y})
        }
        DisplayMessage::SolidFill {
            surface,
            color,
            rects,
        } => json!({"surface": surface, "color": hex(color), "rects": rects}),
        DisplayMessage::SurfaceToCache {
            surface,
            slot,
            rect,
        } => json!({"surface": surface, "slot": slot, "rect": rect}),
        DisplayMessage::CacheToSurface {
            slot,
            surface,
            points,
        } => json!({"slot": slot, "surface": surface, "points": points}),
        DisplayMessage::EvictCache { slot } => json!({"slot": slot}),
        DisplayMessage::Packed { data, count } => {
            let mut v = json!({"data": hex(data)});
            if let Some(count) = count {
                v["count"] = json!(count);
            }
            v
        }
        DisplayMessage::CodecPart(part) => {
            json!({"codec": part.codec, "payload": hex(&part.payload)})
        }
    };
    v["type"] = json!(m.name());
    v
}

fn video_json(m: &VideoMessage) -> Value {
    let mut v = match m {
        VideoMessage::VideoConfig(c) => {
            let mut v = json!({
                "codec": c.codec,
                "width": c.width,
                "height": c.height,
                "picture_width": c.picture_width,
                "picture_height": c.picture_height,
            });
            // The colour appears only when it isn't the default, bt709-full.
            if c.color != VideoColor::Bt709Full {
                v["color"] = json!(c.color.as_str());
            }
            v
        }
        VideoMessage::VideoFrame(f) => {
            let mut v = json!({
                "frame": f.frame,
                "key": f.key,
                "refine": f.refine,
                "data": hex(&f.data),
            });
            // A frame stream's (README §3a): `after` appears only when it is set.
            if let Some(after) = f.after {
                v["after"] = json!(after);
            }
            // What it codes, when it says.
            if let Some(coded) = &f.coded {
                v["coded"] = json!(coded);
            }
            v
        }
        VideoMessage::Screen(s) => json!({
            "width": s.width,
            "height": s.height,
            "tiles": s.tiles.iter().map(|t| json!([t.x, t.y, t.width, t.height, t.bytes])).collect::<Vec<_>>(),
            "data": hex(&s.data),
        }),
        VideoMessage::Exact(e) => {
            let mut v = json!({
                "x": e.x,
                "y": e.y,
                "width": e.width,
                "height": e.height,
                "data": hex(&e.data),
            });
            // When it says so.
            if e.fresh {
                v["fresh"] = json!(true);
            }
            if e.zstd {
                v["zstd"] = json!(true);
            }
            v
        }
        VideoMessage::Still(s) => json!({
            "source": s.source,
            "width": s.width,
            "height": s.height,
            "surface_width": s.surface_width,
            "surface_height": s.surface_height,
            "reason": s.reason.as_str(),
            "data": hex(&s.data),
        }),
    };
    v["type"] = json!(m.name());
    v
}

fn terminal_json(m: &TerminalMessage) -> Value {
    let mut v = match m {
        TerminalMessage::Input { data } | TerminalMessage::Output { data } => {
            json!({"data": hex(data)})
        }
        TerminalMessage::Resize { cols, rows } => json!({"cols": cols, "rows": rows}),
        TerminalMessage::Diff(d) => {
            let mut v = json!({
                "seq": d.seq,
                "epoch": d.epoch,
                "cols": d.cols,
                "rows": d.rows,
                "data": hex(&d.data),
                "full": d.full,
            });
            if let Some(gap) = d.gap {
                v["gap"] = json!(gap);
            }
            if let Some(colors) = d.colors {
                v["colors"] = json!(colors);
            }
            if let Some(ack) = d.echo_ack {
                v["echo_ack"] = json!(ack);
            }
            v
        }
        TerminalMessage::Ack { seq } => json!({"seq": seq}),
        TerminalMessage::Key(k) => {
            let mut v = json!({
                "key": k.key,
                "code": k.code,
                "mods": k.mods,
                "action": k.action.as_u64(),
            });
            if let Some(text) = &k.text {
                v["text"] = json!(text);
            }
            if let Some(seq) = k.seq {
                v["seq"] = json!(seq);
            }
            v
        }
        TerminalMessage::Paste { text, seq } => {
            let mut v = json!({"text": text});
            if let Some(seq) = seq {
                v["seq"] = json!(seq);
            }
            v
        }
        TerminalMessage::Clipboard { text } => json!({"text": text}),
        TerminalMessage::Appearance(a) => json!({"theme": a.theme, "cell_px": a.cell_px}),
        TerminalMessage::Mouse(m) => json!({
            "action": m.action.as_u64(),
            "button": m.button.as_u64(),
            "mods": m.mods,
            "x": m.x,
            "y": m.y,
        }),
        TerminalMessage::Focus { focused } => json!({"focused": focused}),
        TerminalMessage::Modes(m) => {
            json!({
                "mouse": m.mouse,
                "focus": m.focus,
                "alt_scroll": m.alt_scroll,
                "releases": m.releases,
            })
        }
        TerminalMessage::Notice(n) => notice_json(n),
    };
    v["type"] = json!(m.name());
    v
}

fn control_json(m: &ControlMessage) -> Value {
    let mut v = match m {
        ControlMessage::Hello(Hello {
            versions,
            client_mode,
            user_agent,
            ticket,
            video_received,
            exact,
            screen,
            exact_zstd,
            packed_many,
        }) => {
            let mut v = json!({"versions": versions, "client_mode": client_mode.as_str()});
            if let Some(ua) = user_agent {
                v["user_agent"] = json!(ua);
            }
            if let Some(ticket) = ticket {
                v["ticket"] = json!(ticket);
            }
            if *video_received {
                v["video_received"] = json!(true);
            }
            if *exact {
                v["exact"] = json!(true);
            }
            if *screen {
                v["screen"] = json!(true);
            }
            if *exact_zstd {
                v["exact_zstd"] = json!(true);
            }
            if *packed_many {
                v["packed_many"] = json!(true);
            }
            v
        }
        ControlMessage::Welcome(Welcome {
            version,
            connection_id,
            server_version,
            heartbeat_ms,
        }) => json!({
            "version": version,
            "connection_id": connection_id,
            "server_version": server_version,
            "heartbeat_ms": heartbeat_ms,
        }),
        ControlMessage::Ping { nonce } | ControlMessage::Pong { nonce } => json!({"nonce": nonce}),
        ControlMessage::Error { code, message } => {
            let mut v = json!({"code": code});
            if let Some(message) = message {
                v["message"] = json!(message);
            }
            v
        }
        ControlMessage::Open(Open {
            target,
            cols,
            rows,
            theme,
            cell_px,
            egress,
            size,
            keyboard,
            audio,
            scale,
            pack,
            video,
        }) => {
            let mut v = json!({"target": target});
            if let Some(cols) = cols {
                v["cols"] = json!(cols);
            }
            if let Some(rows) = rows {
                v["rows"] = json!(rows);
            }
            if let Some(theme) = theme {
                v["theme"] = json!(theme);
            }
            if let Some(cell_px) = cell_px {
                v["cell_px"] = json!(cell_px);
            }
            if let Some(egress) = egress {
                v["egress"] = json!(egress.as_str());
            }
            if let Some(size) = size {
                v["size"] = json!(size);
            }
            if let Some(keyboard) = keyboard {
                v["keyboard"] = json!(keyboard);
            }
            if let Some(audio) = audio {
                v["audio"] = json!(audio.as_str());
            }
            if let Some(scale) = scale {
                v["scale"] = json!(scale);
            }
            if let Some(pack) = pack {
                v["pack"] = json!(pack.as_str());
            }
            if let Some(video) = video {
                v["video"] = json!(video.names());
            }
            v
        }
        ControlMessage::Opened {
            session_id,
            channel,
            viewer_id,
        } => json!({"session_id": session_id, "channel": channel, "viewer_id": viewer_id}),
        ControlMessage::Lease {
            state,
            role,
            request,
            reason,
        } => {
            let mut v = json!({"state": state.as_str(), "role": role.as_str()});
            if let Some(request) = request {
                v["request"] = json!(request.as_str());
            }
            if let Some(reason) = reason {
                v["reason"] = json!(reason);
            }
            v
        }
        ControlMessage::Watchers(w) => json!({
            "count": w.count,
            "numbers": w.numbers,
            "names": w.names,
            "roles": w.roles.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
            "you": w.you,
        }),
        ControlMessage::Marks(m) => json!({
            "screen": [m.screen.0, m.screen.1],
            "ids": m.ids,
            "kinds": m.kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
            "rects": m.rects,
            "labels": m.labels,
            "texts": m.texts,
        }),
        ControlMessage::Files(m) => files_json(m),
        ControlMessage::Join {
            session_id,
            egress,
            audio,
            pack,
            video,
        } => {
            let mut v = json!({"session_id": session_id});
            if let Some(egress) = egress {
                v["egress"] = json!(egress.as_str());
            }
            if let Some(audio) = audio {
                v["audio"] = json!(audio.as_str());
            }
            if let Some(pack) = pack {
                v["pack"] = json!(pack.as_str());
            }
            if let Some(video) = video {
                v["video"] = json!(video.names());
            }
            v
        }
        ControlMessage::Joined {
            session_id,
            channel,
            viewer_id,
            role,
            recording,
        } => {
            let mut v = json!({
                "session_id": session_id,
                "channel": channel,
                "viewer_id": viewer_id,
                "role": role.as_str(),
            });
            if let Some(recording) = recording {
                v["recording"] = json!(recording);
            }
            v
        }
        ControlMessage::Resume {
            session_id,
            viewer_id,
            last_seq,
            egress,
            display_seq,
            audio,
            pack,
            video,
        } => {
            let mut v =
                json!({"session_id": session_id, "viewer_id": viewer_id, "last_seq": last_seq});
            if let Some(egress) = egress {
                v["egress"] = json!(egress.as_str());
            }
            if let Some(seq) = display_seq {
                v["display_seq"] = json!(seq);
            }
            if let Some(audio) = audio {
                v["audio"] = json!(audio.as_str());
            }
            if let Some(pack) = pack {
                v["pack"] = json!(pack.as_str());
            }
            if let Some(video) = video {
                v["video"] = json!(video.names());
            }
            v
        }
        ControlMessage::Resumed {
            session_id,
            channel,
            role,
            display_seq,
        } => {
            let mut v =
                json!({"session_id": session_id, "channel": channel, "role": role.as_str()});
            if let Some(seq) = display_seq {
                v["display_seq"] = json!(seq);
            }
            v
        }
        ControlMessage::Close => json!({}),
        ControlMessage::Challenge(Challenge { nonce }) => json!({"nonce": hex(nonce)}),
        ControlMessage::Proof(Proof { signature }) => json!({"signature": hex(signature)}),
        ControlMessage::AuthPrompt(AuthPrompt {
            round,
            prompts,
            echo,
            name,
            instruction,
        }) => {
            let echo: Vec<u64> = echo.iter().map(|&e| u64::from(e)).collect();
            let mut v = json!({"round": round, "prompts": prompts, "echo": echo});
            if let Some(name) = name {
                v["name"] = json!(name);
            }
            if let Some(instruction) = instruction {
                v["instruction"] = json!(instruction);
            }
            v
        }
        ControlMessage::AuthAnswer(AuthAnswer { round, answers }) => {
            json!({"round": round, "answers": answers.as_slice()})
        }
        ControlMessage::Closed(Closed {
            reason,
            exit_status,
            exit_signal,
        }) => {
            let mut v = json!({"reason": reason.as_str()});
            if let Some(status) = exit_status {
                v["exit_status"] = json!(status);
            }
            if let Some(signal) = exit_signal {
                v["exit_signal"] = json!(signal);
            }
            v
        }
    };
    v["type"] = json!(m.name());
    v
}

fn expected_error(case: &Value) -> DecodeError {
    let code = case["error"].as_str().expect("error is a string");
    DecodeError::from_code(code).unwrap_or_else(|| panic!("unknown error code {code}"))
}

fn check_case(case: &Value) -> Result<(), String> {
    let input = unhex(case["hex"].as_str().ok_or("hex")?);
    let canonical = unhex(
        case.get("canonical_hex")
            .and_then(Value::as_str)
            .unwrap_or(case["hex"].as_str().unwrap()),
    );
    match case["kind"].as_str() {
        Some("frame") => {
            let decoded = decode_frames(&input);
            if case.get("error").is_some() {
                let want = expected_error(case);
                return match decoded {
                    Err(e) if e == want => Ok(()),
                    other => Err(format!("want error {want}, got {other:?}")),
                };
            }
            let frames = decoded.map_err(|e| format!("decode failed: {e}"))?;
            let got: Vec<Value> = frames.iter().map(frame_json).collect();
            if Value::Array(got.clone()) != case["frames"] {
                return Err(format!("decoded {got:?}, want {}", case["frames"]));
            }
            let mut reencoded = Vec::new();
            for f in &frames {
                f.encode(&mut reencoded);
            }
            if reencoded != canonical {
                return Err(format!(
                    "re-encoded to {}, want {}",
                    hex(&reencoded),
                    hex(&canonical)
                ));
            }
            let mut r = Reassembler::default();
            for f in frames {
                r.push(f).map_err(|e| format!("reassembly failed: {e}"))?;
            }
            Ok(())
        }
        Some("message") => {
            let channel = case["channel"].as_u64().ok_or("channel")?;
            let decoded = decode_message(channel, &input);
            if case.get("error").is_some() {
                let want = expected_error(case);
                return match decoded {
                    Err(e) if e == want => Ok(()),
                    other => Err(format!("want error {want}, got {other:?}")),
                };
            }
            let message = decoded.map_err(|e| format!("decode failed: {e}"))?;
            let got = message_json(&message);
            if got != case["message"] {
                return Err(format!("decoded {got}, want {}", case["message"]));
            }
            let reencoded = message.encode();
            if reencoded != canonical {
                return Err(format!(
                    "re-encoded to {}, want {}",
                    hex(&reencoded),
                    hex(&canonical)
                ));
            }
            Ok(())
        }
        other => Err(format!("unknown kind {other:?}")),
    }
}

#[test]
fn swp_golden_vectors() {
    let vectors: Value = serde_json::from_str(VECTORS).expect("vectors.json parses");
    let cases = vectors["cases"].as_array().expect("cases");
    assert!(cases.len() >= 25);
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|c| check_case(c).err().map(|e| format!("{}: {e}", c["name"])))
        .collect();
    assert!(
        failures.is_empty(),
        "failing vectors:\n{}",
        failures.join("\n")
    );
}

#[test]
fn client_modes_round_trip() {
    for mode in [ClientMode::Desktop, ClientMode::Basic, ClientMode::Lite] {
        assert_eq!(ClientMode::parse(mode.as_str()), Some(mode));
    }
}

/// What a hostile host can put into the files messages, and the vector with the bytes the server
/// sends for it, which the page's decoder reads too.
#[test]
fn what_a_host_chooses_reaches_the_page_as_a_message_it_reads() {
    let copied = |names: &[&str], count, bytes| FilesMessage::Copied {
        offer: "clipboard-1".into(),
        way: "clipboard".into(),
        count,
        names: names.iter().map(|n| (*n).into()).collect(),
        bytes,
    };
    let transfer = |size, code: Option<&str>| FilesMessage::Transfer {
        transfer: "t-1".into(),
        state: "going".into(),
        bytes: u64::MAX,
        size,
        code: code.map(Into::into),
    };
    let notice = |name: &str, text: &str| FilesMessage::Notice {
        name: Some(name.into()),
        text: text.into(),
    };
    // 1,023 bytes, then a character of two: cut before it.
    let cut = format!("x{}", "é".repeat(600));
    let long = "é".repeat(600);
    let FilesMessage::Copied { names, .. } = copied(&[&cut], 1, None).fitted().unwrap() else {
        unreachable!()
    };
    assert_eq!(names, [format!("x{}", "é".repeat(511))]);
    let drive = FilesMessage::Copied {
        offer: "drive-1".into(),
        way: "drive".into(),
        count: u64::MAX,
        names: vec![
            "\0\n\u{85}".into(),
            "line\r\n one".into(),
            long,
            String::new(),
        ],
        bytes: Some(files::MAX_NUMBER),
    };
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    for (name, hostile) in [
        (
            "file-notice-of-no-file",
            notice("", "Cancel the download first"),
        ),
        (
            "files-hostile-copied-sizes",
            copied(&["a", "b"], 2, Some(1 << 53)),
        ),
        (
            "files-hostile-copied-sizes",
            copied(&["a", "b"], 2, Some(1 << 62)),
        ),
        (
            "files-hostile-copied-sizes",
            copied(&["a", "b"], 2, Some(u64::MAX)),
        ),
        ("files-hostile-copied-names", drive),
        (
            "files-hostile-copied-nameless",
            copied(&["\u{1b}", ""], 0, None),
        ),
        ("files-hostile-copied-nameless", copied(&[], 1, None)),
        ("files-hostile-transfer", transfer(Some(u64::MAX), Some(""))),
        (
            "files-hostile-transfer",
            transfer(Some(1 << 53), Some(&"c".repeat(65))),
        ),
        (
            "files-hostile-notice",
            notice("\u{7}\u{1b}", "no\u{1b}[2J\n"),
        ),
    ] {
        let fitted = hostile.fitted().expect(name);
        let case = vectors["cases"].as_array().unwrap().iter();
        let case = case.clone().find(|c| c["name"] == name).expect(name);
        let sent = Message::Control(ControlMessage::Files(fitted)).encode();
        assert_eq!(hex(&sent), case["hex"].as_str().unwrap(), "{name}");
    }

    // Nothing can be made of these.
    let gone = |offer: &str| FilesMessage::Gone {
        offer: offer.into(),
    };
    let wanted = |offset, until| FilesMessage::Wanted {
        transfer: "t-1".into(),
        file: 0,
        offset,
        until,
    };
    for hostile in [
        gone(""),
        gone(&"o".repeat(65)),
        wanted(0, u64::MAX),
        wanted(1 << 53, 0),
        notice("a", "\u{1b}\r\n"),
    ] {
        assert_eq!(hostile.clone().fitted(), None, "{hostile:?}");
    }

    let sizes = |all: &[Option<u64>]| files::size_of_all(all.iter().copied());
    assert_eq!(sizes(&[]), Some(0));
    assert_eq!(sizes(&[Some(3), Some(4)]), Some(7));
    assert_eq!(sizes(&[Some(3), None]), None);
    assert_eq!(sizes(&[Some(1 << 63), Some(1 << 63)]), None);
    assert_eq!(sizes(&[Some(files::MAX_NUMBER), Some(1)]), None);
}
