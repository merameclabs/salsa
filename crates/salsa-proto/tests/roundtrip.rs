//! Property tests: encoding then decoding is the identity.

use proptest::prelude::*;
use salsa_proto::DecodeError;
use salsa_proto::channel::{
    CONTROL, CURSOR, DISPLAY, FEEDBACK, INPUT, Message, TERMINAL, VIDEO, decode_message, name,
};
use salsa_proto::control::{
    AudioCodec, AuthAnswer, AuthPrompt, Challenge, ClientMode, CloseReason, Closed, ControlMessage,
    Egress, Hello, KEYBOARD_LAYOUTS, LeaseState, MAX_ANSWER_BYTES, MAX_AUTH_INSTRUCTION_BYTES,
    MAX_AUTH_NAME_BYTES, MAX_AUTH_PROMPTS, MAX_DESKTOP_SCALE, MAX_DESKTOP_SIDE, MAX_PROMPT_BYTES,
    MAX_REQUEST_REASON_BYTES, MAX_TERMINAL_SIZE, MAX_TICKET, MAX_USER_AGENT,
    MAX_WATCHER_NAME_BYTES, MAX_WATCHERS_LISTED, MIN_DESKTOP_SCALE, MIN_DESKTOP_SIDE, Open, Pack,
    Proof, RequestKind, Role, Watchers, Welcome,
};
use salsa_proto::control::{MAX_MARK_LABEL_BYTES, MAX_MARK_TEXT_BYTES, MAX_MARKS, MarkKind, Marks};
use salsa_proto::cursor::{
    Act, ActKind, CursorMessage, CursorShape, MAX_ACT_COUNT, MAX_ACT_KEYS, MAX_ACT_POINTS,
    MAX_ACT_SCROLL, MAX_CURSOR_COORD, MAX_CURSOR_SIDE,
};
use salsa_proto::display::{
    CODEC_ALPHA, CODEC_CLEARCODEC, CODEC_JPEG, CODEC_PLANAR, CODEC_PROGRESSIVE, CODEC_UNCOMPRESSED,
    CODEC_ZSTD_RAW, Codec, DisplayMessage, EpochReason, MAX_CACHE_SLOT, MAX_COORD,
    MAX_POINT_VALUES, MAX_RECT_VALUES, MAX_SIDE,
};
use salsa_proto::feedback::FeedbackMessage;
use salsa_proto::frame::{
    FLAG_MORE, Frame, MAX_FRAME_PAYLOAD, Reassembler, decode_frames, encode_message,
};
use salsa_proto::input::{InputMessage, MAX_KEYSYM, MAX_POINTER_COORD, Pointer, Wheel};
use salsa_proto::terminal::{
    Appearance, Diff, Key, KeyAction, MAX_CELL_PX, MAX_INPUT, MAX_NOTICE_FIELD, Modes, Mouse,
    MouseAction, MouseButton, Notice, NoticeAction, TerminalMessage, Theme,
};
use salsa_proto::varint;
use salsa_proto::video::{
    MAX_VIDEO_SIDE, Still, StillReason, VideoColor, VideoConfig, VideoFrame, VideoMessage,
};

fn uint() -> impl Strategy<Value = u64> {
    prop_oneof![0..64u64, 0..16_384u64, 0..(1u64 << 30), 0..=varint::MAX]
}

fn text(max: usize) -> impl Strategy<Value = String> {
    proptest::string::string_regex(&format!("(?s).{{0,{max}}}"))
        .unwrap()
        .prop_map(move |mut s| {
            while s.len() > max {
                s.pop();
            }
            s
        })
}

fn control_message() -> impl Strategy<Value = ControlMessage> {
    let mode = prop_oneof![
        Just(ClientMode::Desktop),
        Just(ClientMode::Basic),
        Just(ClientMode::Lite)
    ];
    prop_oneof![
        (
            proptest::collection::vec(uint(), 1..6),
            mode,
            proptest::option::of(text(MAX_USER_AGENT)),
            proptest::option::of(text(MAX_TICKET)),
            any::<bool>()
        )
            .prop_map(
                |(versions, client_mode, user_agent, ticket, video_received)| {
                    ControlMessage::Hello(Hello {
                        versions,
                        client_mode,
                        user_agent,
                        ticket,
                        video_received,
                        exact: false,
                        screen: false,
                        exact_zstd: false,
                        packed_many: false,
                    })
                }
            ),
        (uint(), text(40), text(20), uint()).prop_map(
            |(version, connection_id, server_version, heartbeat_ms)| {
                ControlMessage::Welcome(Welcome {
                    version,
                    connection_id,
                    server_version,
                    heartbeat_ms,
                })
            }
        ),
        uint().prop_map(|nonce| ControlMessage::Ping { nonce }),
        uint().prop_map(|nonce| ControlMessage::Pong { nonce }),
        (text(40), proptest::option::of(text(200)))
            .prop_map(|(code, message)| ControlMessage::Error { code, message }),
        (
            text(63),
            proptest::option::of(1..=MAX_TERMINAL_SIZE),
            proptest::option::of(1..=MAX_TERMINAL_SIZE),
            proptest::option::of(theme()),
            proptest::option::of(cell_px()),
            proptest::option::of(egress()),
            proptest::option::of(desktop_size()),
            proptest::option::of(proptest::sample::select(&KEYBOARD_LAYOUTS[..])),
            proptest::option::of(prop_oneof![Just(AudioCodec::Opus), Just(AudioCodec::Aac)]),
            proptest::option::of(MIN_DESKTOP_SCALE..=MAX_DESKTOP_SCALE),
            proptest::option::of(Just(Pack::Zstd)),
            proptest::option::of(video_codecs())
        )
            .prop_map(
                |(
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
                )| {
                    ControlMessage::Open(Open {
                        target,
                        cols,
                        rows,
                        theme,
                        cell_px,
                        egress,
                        size,
                        keyboard: keyboard.map(String::from),
                        audio,
                        scale,
                        pack,
                        video,
                    })
                }
            ),
        (text(40), uint(), text(40)).prop_map(|(session_id, channel, viewer_id)| {
            ControlMessage::Opened {
                session_id,
                channel,
                viewer_id,
            }
        }),
        (
            text(40),
            proptest::option::of(egress()),
            proptest::option::of(prop_oneof![Just(AudioCodec::Opus), Just(AudioCodec::Aac)]),
            proptest::option::of(Just(Pack::Zstd)),
            proptest::option::of(video_codecs())
        )
            .prop_map(
                |(session_id, egress, audio, pack, video)| ControlMessage::Join {
                    session_id,
                    egress,
                    audio,
                    pack,
                    video,
                }
            ),
        (
            text(40),
            uint(),
            text(40),
            role(),
            proptest::option::of(text(40))
        )
            .prop_map(|(session_id, channel, viewer_id, role, recording)| {
                ControlMessage::Joined {
                    session_id,
                    channel,
                    viewer_id,
                    role,
                    recording,
                }
            }),
        (
            text(40),
            text(40),
            uint(),
            proptest::option::of(egress()),
            proptest::option::of(1..=varint::MAX),
            proptest::option::of(prop_oneof![Just(AudioCodec::Opus), Just(AudioCodec::Aac)]),
            proptest::option::of(Just(Pack::Zstd)),
            proptest::option::of(video_codecs())
        )
            .prop_map(
                |(session_id, viewer_id, last_seq, egress, display_seq, audio, pack, video)| {
                    ControlMessage::Resume {
                        session_id,
                        viewer_id,
                        last_seq,
                        egress,
                        display_seq,
                        audio,
                        pack,
                        video,
                    }
                }
            ),
        (
            text(40),
            uint(),
            role(),
            proptest::option::of(1..=varint::MAX)
        )
            .prop_map(|(session_id, channel, role, display_seq)| {
                ControlMessage::Resumed {
                    session_id,
                    channel,
                    role,
                    display_seq,
                }
            }),
        Just(ControlMessage::Close),
        proptest::array::uniform32(any::<u8>())
            .prop_map(|nonce| ControlMessage::Challenge(Challenge { nonce })),
        proptest::collection::vec(any::<u8>(), 64).prop_map(|signature| {
            ControlMessage::Proof(Proof {
                signature: signature.try_into().unwrap(),
            })
        }),
        (
            prop_oneof![
                Just(CloseReason::Exit),
                Just(CloseReason::ClientClosed),
                Just(CloseReason::AdapterFailed),
                Just(CloseReason::TargetClosed),
                Just(CloseReason::RecordingFailed),
                Just(CloseReason::DisplayFailed),
                Just(CloseReason::DisplayLost),
                Just(CloseReason::Error),
            ],
            proptest::option::of(uint()),
            proptest::option::of(text(10))
        )
            .prop_map(|(reason, exit_status, exit_signal)| {
                ControlMessage::Closed(Closed {
                    reason,
                    exit_status,
                    exit_signal,
                })
            }),
        (
            1..=varint::MAX,
            proptest::collection::vec(
                (text(MAX_PROMPT_BYTES), any::<bool>()),
                1..=MAX_AUTH_PROMPTS
            ),
            proptest::option::of(text(MAX_AUTH_NAME_BYTES)),
            proptest::option::of(text(MAX_AUTH_INSTRUCTION_BYTES))
        )
            .prop_map(|(round, prompts, name, instruction)| {
                let (prompts, echo) = prompts.into_iter().unzip();
                ControlMessage::AuthPrompt(AuthPrompt {
                    round,
                    prompts,
                    echo,
                    name,
                    instruction,
                })
            }),
        (
            1..=varint::MAX,
            proptest::collection::vec(text(MAX_ANSWER_BYTES), 1..=MAX_AUTH_PROMPTS)
        )
            .prop_map(|(round, answers)| {
                ControlMessage::AuthAnswer(AuthAnswer {
                    round,
                    answers: answers.into(),
                })
            }),
        (
            prop_oneof![
                Just(LeaseState::Agent),
                Just(LeaseState::Paused),
                Just(LeaseState::Person)
            ],
            role(),
            proptest::option::of((
                proptest::sample::select(RequestKind::ALL.to_vec()),
                "[a-zA-Z0-9 <>/.,!]{1,120}"
            ))
        )
            .prop_map(|(state, role, request)| ControlMessage::Lease {
                state,
                role,
                request: request.as_ref().map(|(k, _)| *k),
                reason: request.map(|(_, r)| r),
            }),
        watchers().prop_map(ControlMessage::Watchers),
        marks().prop_map(ControlMessage::Marks),
    ]
}

/// A valid `Watchers`: 1–64 increasing numbers, names of 1–256 bytes, `you` among them.
fn watchers() -> impl Strategy<Value = Watchers> {
    proptest::collection::btree_set(1..=10_000u64, 1..=MAX_WATCHERS_LISTED)
        .prop_flat_map(|numbers| {
            let n = numbers.len();
            let numbers: Vec<u64> = numbers.into_iter().collect();
            (
                Just(numbers),
                proptest::collection::vec(
                    text(MAX_WATCHER_NAME_BYTES).prop_filter("non-empty", |s| !s.is_empty()),
                    n,
                ),
                proptest::collection::vec(role(), n),
                0..n,
                0..1000u64,
            )
        })
        .prop_map(|(numbers, names, roles, you, more)| Watchers {
            count: numbers.len() as u64 + more,
            you: numbers[you],
            numbers,
            names,
            roles,
        })
}

/// A valid `Marks`: 0–16 increasing ids on a screen, each mark within it, a note with its text.
fn marks() -> impl Strategy<Value = Marks> {
    let mark = (
        proptest::sample::select(MarkKind::ALL.to_vec()),
        0..1000u64,
        0..600u64,
        1..280u64,
        1..200u64,
        text(MAX_MARK_LABEL_BYTES),
        text(MAX_MARK_TEXT_BYTES).prop_filter("non-empty", |s| !s.is_empty()),
    );
    (
        proptest::collection::btree_set(1..=10_000u64, 0..=MAX_MARKS),
        proptest::collection::vec(mark, MAX_MARKS),
    )
        .prop_map(|(ids, marks)| {
            let mut m = Marks {
                screen: (1280, 800),
                ids: ids.iter().copied().collect(),
                kinds: Vec::new(),
                rects: Vec::new(),
                labels: Vec::new(),
                texts: Vec::new(),
            };
            for (kind, x, y, w, h, label, text) in marks.into_iter().take(ids.len()) {
                let (w, h) = if kind.sized() { (w, h) } else { (0, 0) };
                m.kinds.push(kind);
                m.rects.extend([x, y, w, h]);
                m.labels.push(label);
                m.texts.push(if kind == MarkKind::Note {
                    text
                } else {
                    String::new()
                });
            }
            m
        })
}

#[test]
fn lease_and_cursor_position_codecs_follow_their_rules() {
    use salsa_proto::message::MessageWriter;
    // Both round trip, through the channel's decoder too.
    for state in [LeaseState::Agent, LeaseState::Paused, LeaseState::Person] {
        for role in [Role::Controller, Role::Viewer] {
            let m = ControlMessage::Lease {
                state,
                role,
                request: None,
                reason: None,
            };
            assert_eq!(ControlMessage::decode(&m.encode()), Ok(m.clone()));
            assert_eq!(m.name(), "Lease");
            assert_eq!(m.msg_type(), 18);
        }
    }
    for (x, y) in [(0, 0), (400, 300), (MAX_CURSOR_COORD, MAX_CURSOR_COORD)] {
        let m = CursorMessage::CursorPosition { x, y };
        assert_eq!(CursorMessage::decode(&m.encode()), Ok(m.clone()));
        assert_eq!(m.name(), "CursorPosition");
        assert_eq!(m.msg_type(), 2);
        assert_eq!(
            decode_message(CURSOR, &m.encode()),
            Ok(Message::Cursor(m.clone()))
        );
    }
    // An unknown state or role is invalid_value; a missing one is missing_field.
    let lease = |state: Option<&str>, role: Option<&str>| {
        let mut w = MessageWriter::new(18);
        if let Some(state) = state {
            w.string(1, state);
        }
        if let Some(role) = role {
            w.string(2, role);
        }
        ControlMessage::decode(&w.finish())
    };
    assert!(lease(Some("person"), Some("viewer")).is_ok());
    assert_eq!(
        lease(Some("human"), Some("viewer")),
        Err(DecodeError::InvalidValue)
    );
    assert_eq!(
        lease(Some("agent"), Some("owner")),
        Err(DecodeError::InvalidValue)
    );
    assert_eq!(lease(Some("agent"), None), Err(DecodeError::MissingField));
    assert_eq!(lease(None, Some("viewer")), Err(DecodeError::MissingField));
    // A coordinate over 8191 is invalid_value; a missing one is missing_field.
    let position = |x: Option<u64>, y: Option<u64>| {
        let mut w = MessageWriter::new(2);
        if let Some(x) = x {
            w.uint(1, x);
        }
        if let Some(y) = y {
            w.uint(2, y);
        }
        CursorMessage::decode(&w.finish())
    };
    assert!(position(Some(8191), Some(8191)).is_ok());
    assert_eq!(
        position(Some(8192), Some(0)),
        Err(DecodeError::InvalidValue)
    );
    assert_eq!(
        position(Some(0), Some(8192)),
        Err(DecodeError::InvalidValue)
    );
    assert_eq!(position(Some(1), None), Err(DecodeError::MissingField));
    assert_eq!(position(None, Some(1)), Err(DecodeError::MissingField));
}

#[test]
fn swp_epoch_reset_roundtrip() {
    use salsa_proto::message::MessageWriter;
    // `reset`, a target's in-channel reset of its graphics pipeline, round trips through
    // the channel's decoder like the other reasons.
    for reason in [
        EpochReason::Start,
        EpochReason::Resize,
        EpochReason::Refresh,
        EpochReason::Reset,
    ] {
        assert_eq!(EpochReason::parse(reason.as_str()), Some(reason));
    }
    let m = DisplayMessage::Epoch {
        epoch: 2,
        reason: EpochReason::Reset,
    };
    assert_eq!(DisplayMessage::decode(&m.encode()), Ok(m.clone()));
    assert_eq!(
        decode_message(DISPLAY, &m.encode()),
        Ok(Message::Display(m.clone()))
    );
    assert_eq!(EpochReason::Reset.as_str(), "reset");
    // An unknown reason is still invalid_value.
    let epoch = |reason: &str| {
        let mut w = MessageWriter::new(1);
        w.uint(1, 2).string(2, reason);
        DisplayMessage::decode(&w.finish())
    };
    assert!(epoch("reset").is_ok());
    assert_eq!(epoch("reboot"), Err(DecodeError::InvalidValue));
    assert_eq!(epoch("Reset"), Err(DecodeError::InvalidValue));
}

#[test]
fn open_keyboard_takes_a_known_layout_only() {
    use salsa_proto::message::MessageWriter;
    // Each of the eight ids round trips, through the channel's decoder too.
    assert_eq!(
        KEYBOARD_LAYOUTS,
        ["us", "gb", "de", "fr", "es", "it", "se", "jp"]
    );
    for id in KEYBOARD_LAYOUTS {
        let m = ControlMessage::Open(Open {
            target: "dev-rdp".into(),
            keyboard: Some(id.into()),
            ..Open::default()
        });
        assert_eq!(ControlMessage::decode(&m.encode()), Ok(m.clone()));
        assert_eq!(
            decode_message(CONTROL, &m.encode()),
            Ok(Message::Control(m))
        );
    }
    // Any other string is refused at decode, though a client may encode it.
    for other in ["xx", "", "US", "de ", "en-us", "ja"] {
        let m = ControlMessage::Open(Open {
            target: "dev-rdp".into(),
            keyboard: Some(other.into()),
            ..Open::default()
        });
        assert_eq!(
            ControlMessage::decode(&m.encode()),
            Err(DecodeError::InvalidValue),
            "{other:?}"
        );
    }
    // Not a string at all.
    let mut w = MessageWriter::new(6);
    w.string(1, "dev-rdp").uint(8, 3);
    assert_eq!(
        ControlMessage::decode(&w.finish()),
        Err(DecodeError::InvalidValue)
    );
    // Without it, None.
    let m = ControlMessage::Open(Open {
        target: "dev-rdp".into(),
        ..Open::default()
    });
    let Ok(ControlMessage::Open(open)) = ControlMessage::decode(&m.encode()) else {
        panic!("an Open without keyboard didn't decode");
    };
    assert_eq!(open.keyboard, None);
}

#[test]
fn sync_carries_the_lock_states() {
    use salsa_proto::message::MessageWriter;
    // Channel 1's type 5, `locks` 0–15.
    for locks in [0, 1, 6, 15] {
        let m = InputMessage::Sync { locks };
        assert_eq!(m.name(), "Sync");
        assert_eq!(m.msg_type(), 5);
        assert_eq!(InputMessage::decode(&m.encode()), Ok(m.clone()));
        assert_eq!(decode_message(INPUT, &m.encode()), Ok(Message::Input(m)));
    }
    for over in [16, 255, 1 << 20] {
        let mut w = MessageWriter::new(5);
        w.uint(1, over);
        assert_eq!(
            InputMessage::decode(&w.finish()),
            Err(DecodeError::InvalidValue),
            "{over}"
        );
    }
    assert_eq!(
        InputMessage::decode(&MessageWriter::new(5).finish()),
        Err(DecodeError::MissingField)
    );
}

/// Channel 1's `Resize` (type 6): an even width and a height, each
/// 200–8192, and a scale of 100–500, all required.
#[test]
fn desktop_resize_carries_an_even_width_a_height_and_a_scale() {
    use salsa_proto::message::MessageWriter;
    for (width, height, scale) in [(200, 200, 100), (8192, 8192, 500), (1600, 900, 150)] {
        let m = InputMessage::Resize {
            width,
            height,
            scale,
        };
        assert_eq!(m.name(), "Resize");
        assert_eq!(m.msg_type(), 6);
        assert_eq!(InputMessage::decode(&m.encode()), Ok(m.clone()));
        assert_eq!(decode_message(INPUT, &m.encode()), Ok(Message::Input(m)));
    }
    let resize = |fields: &[(u64, u64)]| {
        let mut w = MessageWriter::new(6);
        for &(tag, value) in fields {
            w.uint(tag, value);
        }
        InputMessage::decode(&w.finish())
    };
    for bad in [
        [(1, 1601), (2, 900), (3, 100)],
        [(1, 198), (2, 900), (3, 100)],
        [(1, 8194), (2, 900), (3, 100)],
        [(1, 1600), (2, 199), (3, 100)],
        [(1, 1600), (2, 8193), (3, 100)],
        [(1, 1600), (2, 900), (3, 99)],
        [(1, 1600), (2, 900), (3, 501)],
        [(1, 1600), (2, 900), (3, 0)],
    ] {
        assert_eq!(resize(&bad), Err(DecodeError::InvalidValue), "{bad:?}");
    }
    let whole = [(1, 1600), (2, 900), (3, 150)];
    for missing in 0..3 {
        let fields: Vec<_> = whole
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != missing)
            .map(|(_, f)| *f)
            .collect();
        assert_eq!(
            resize(&fields),
            Err(DecodeError::MissingField),
            "{fields:?}"
        );
    }
}

/// `Open.scale` (tag 10), optional, 100–500.
#[test]
fn open_scale_is_a_percentage_from_100_to_500() {
    use salsa_proto::message::MessageWriter;
    for scale in [MIN_DESKTOP_SCALE, 200, MAX_DESKTOP_SCALE] {
        let m = ControlMessage::Open(Open {
            target: "dev-rdp".into(),
            size: Some([2560, 1600]),
            scale: Some(scale),
            ..Open::default()
        });
        assert_eq!(
            decode_message(CONTROL, &m.encode()),
            Ok(Message::Control(m))
        );
    }
    for bad in [0, 99, 501, 1 << 20] {
        let open = MessageWriter::new(6)
            .string(1, "dev-rdp")
            .uint(10, bad)
            .finish();
        assert_eq!(
            ControlMessage::decode(&open),
            Err(DecodeError::InvalidValue),
            "{bad}"
        );
    }
    // Absent is None, and an Open without it encodes with no trace of the field.
    let without = MessageWriter::new(6)
        .string(1, "dev-rdp")
        .uints(7, &[1024, 768])
        .string(9, "opus")
        .finish();
    let Ok(ControlMessage::Open(o)) = ControlMessage::decode(&without) else {
        panic!("an Open without scale didn't decode");
    };
    assert_eq!(o.scale, None);
    assert_eq!(ControlMessage::Open(o).encode(), without);
}

#[test]
fn auth_answer_debug_hides_answers() {
    let answer = AuthAnswer {
        round: 3,
        answers: vec!["xyzzy-314159".into(), "hunter2-2468".into()].into(),
    };
    let message = ControlMessage::AuthAnswer(answer.clone());
    for debug in [
        format!("{answer:?}"),
        format!("{answer:#?}"),
        format!("{message:?}"),
        format!("{message:#?}"),
    ] {
        assert!(debug.contains('3') && debug.contains('2'), "{debug}");
        for needle in ["xyzzy", "314159", "hunter2", "2468"] {
            assert!(!debug.contains(needle), "{debug}");
        }
    }
    assert_eq!(format!("{answer:?}"), "AuthAnswer { round: 3, answers: 2 }");
}

fn theme() -> impl Strategy<Value = Theme> {
    proptest::array::uniform19(0..=0xFF_FFFFu32)
}

fn cell_px() -> impl Strategy<Value = [u16; 2]> {
    proptest::array::uniform2(1..=MAX_CELL_PX)
}

/// `Open.size`: an even width and a height, each 200–8192.
fn desktop_size() -> impl Strategy<Value = [u16; 2]> {
    (
        MIN_DESKTOP_SIDE / 2..=MAX_DESKTOP_SIDE / 2,
        MIN_DESKTOP_SIDE..=MAX_DESKTOP_SIDE,
    )
        .prop_map(|(half, h)| [half * 2, h])
}

/// A set-1 scancode: a make code, or 0xE0xx.
fn scancode() -> impl Strategy<Value = u16> {
    prop_oneof![0x01..=0x7Fu16, 0xE001..=0xE07Fu16]
}

fn egress() -> impl Strategy<Value = Egress> {
    prop_oneof![
        Just(Egress::V),
        Just(Egress::Rects),
        Just(Egress::Passthrough),
        Just(Egress::Stills)
    ]
}

fn role() -> impl Strategy<Value = Role> {
    prop_oneof![Just(Role::Controller), Just(Role::Viewer)]
}

fn terminal_message() -> impl Strategy<Value = TerminalMessage> {
    let data = |max| proptest::collection::vec(any::<u8>(), 0..max);
    let action = prop_oneof![
        Just(KeyAction::Press),
        Just(KeyAction::Repeat),
        Just(KeyAction::Release)
    ];
    prop_oneof![
        data(MAX_INPUT.min(2048)).prop_map(|data| TerminalMessage::Input { data }),
        (uint(), uint()).prop_map(|(cols, rows)| TerminalMessage::Resize { cols, rows }),
        data(4096).prop_map(|data| TerminalMessage::Output { data }),
        (
            uint(),
            uint(),
            uint(),
            uint(),
            data(4096),
            any::<bool>(),
            proptest::option::of((uint(), 1..=varint::MAX)),
            proptest::option::of(proptest::array::uniform3(0..=0xFF_FFFFu32)),
            proptest::option::of(1..=varint::MAX)
        )
            .prop_map(
                |(seq, epoch, cols, rows, data, full, gap, colors, echo_ack)| {
                    TerminalMessage::Diff(Diff {
                        seq,
                        epoch,
                        cols,
                        rows,
                        data,
                        full,
                        gap: gap.map(|(first, count)| [first, count]),
                        colors,
                        echo_ack,
                    })
                }
            ),
        (theme(), cell_px()).prop_map(|(theme, cell_px)| TerminalMessage::Appearance(Appearance {
            theme,
            cell_px
        })),
        (
            prop_oneof![
                Just(MouseAction::Press),
                Just(MouseAction::Release),
                Just(MouseAction::Motion)
            ],
            proptest::sample::select(MouseButton::ALL.to_vec()),
            0..16u64,
            uint(),
            uint()
        )
            .prop_map(
                |(action, button, mods, x, y)| TerminalMessage::Mouse(Mouse {
                    action,
                    button,
                    mods,
                    x,
                    y
                })
            ),
        any::<bool>().prop_map(|focused| TerminalMessage::Focus { focused }),
        (0..=4u8, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
            |(mouse, focus, alt_scroll, releases)| {
                TerminalMessage::Modes(Modes {
                    mouse,
                    focus,
                    alt_scroll,
                    releases,
                })
            }
        ),
        (
            text(MAX_NOTICE_FIELD),
            prop_oneof![Just(NoticeAction::Blocked), Just(NoticeAction::Allowed)],
            1..=varint::MAX,
            proptest::option::of(text(MAX_NOTICE_FIELD))
        )
            .prop_map(
                |(kind, action, count, detail)| TerminalMessage::Notice(Notice {
                    kind,
                    action,
                    count,
                    detail
                })
            ),
        text(500).prop_map(|text| TerminalMessage::Clipboard { text }),
        uint().prop_map(|seq| TerminalMessage::Ack { seq }),
        (
            text(20),
            text(20),
            0..16u64,
            proptest::option::of(text(20)),
            action,
            proptest::option::of(1..=varint::MAX)
        )
            .prop_map(
                |(key, code, mods, text, action, seq)| TerminalMessage::Key(Key {
                    key,
                    code,
                    mods,
                    text,
                    action,
                    seq
                })
            ),
        (text(500), proptest::option::of(1..=varint::MAX))
            .prop_map(|(text, seq)| TerminalMessage::Paste { text, seq }),
    ]
}

fn frame() -> impl Strategy<Value = Frame> {
    (
        uint(),
        any::<bool>(),
        proptest::collection::vec(any::<u8>(), 0..300),
    )
        .prop_map(|(channel, more, payload)| Frame {
            channel,
            flags: if more { FLAG_MORE } else { 0 },
            payload,
        })
}

fn notice() -> impl Strategy<Value = Notice> {
    (
        text(MAX_NOTICE_FIELD),
        prop_oneof![Just(NoticeAction::Blocked), Just(NoticeAction::Allowed)],
        1..=varint::MAX,
        proptest::option::of(text(MAX_NOTICE_FIELD)),
    )
        .prop_map(|(kind, action, count, detail)| Notice {
            kind,
            action,
            count,
            detail,
        })
}

fn input_message() -> impl Strategy<Value = InputMessage> {
    let wheel = prop_oneof![
        Just(Wheel::Up),
        Just(Wheel::Down),
        Just(Wheel::Left),
        Just(Wheel::Right)
    ];
    let max = MAX_POINTER_COORD as i16;
    let motion = -max..=max;
    prop_oneof![
        (
            0..=MAX_POINTER_COORD,
            0..=MAX_POINTER_COORD,
            0..=7u8,
            proptest::option::of(wheel),
            proptest::option::of(1..=varint::MAX),
            proptest::option::of((motion.clone(), motion))
        )
            .prop_map(
                |(x, y, buttons, wheel, seq, relative)| InputMessage::Pointer(Pointer {
                    x,
                    y,
                    buttons,
                    wheel,
                    seq,
                    relative,
                })
            ),
        (
            1..=MAX_KEYSYM,
            any::<bool>(),
            proptest::option::of(scancode())
        )
            .prop_map(|(keysym, down, code)| InputMessage::KeySym { keysym, down, code }),
        (scancode(), any::<bool>()).prop_map(|(code, down)| InputMessage::Scancode { code, down }),
        notice().prop_map(InputMessage::Notice),
        (0..=15u8).prop_map(|locks| InputMessage::Sync { locks }),
        (desktop_size(), MIN_DESKTOP_SCALE..=MAX_DESKTOP_SCALE).prop_map(
            |([width, height], scale)| InputMessage::Resize {
                width,
                height,
                scale
            }
        ),
    ]
}

fn cursor_message() -> impl Strategy<Value = CursorMessage> {
    prop_oneof![
        Just(CursorMessage::CursorShape(CursorShape::default())),
        (
            1..=MAX_CURSOR_SIDE,
            1..=MAX_CURSOR_SIDE,
            any::<u16>(),
            any::<u16>(),
            any::<u8>()
        )
            .prop_map(|(width, height, hx, hy, fill)| {
                CursorMessage::CursorShape(CursorShape {
                    width,
                    height,
                    hot_x: hx % width,
                    hot_y: hy % height,
                    pixels: vec![fill; usize::from(width) * usize::from(height) * 4],
                })
            }),
        (0..=MAX_CURSOR_COORD, 0..=MAX_CURSOR_COORD)
            .prop_map(|(x, y)| CursorMessage::CursorPosition { x, y }),
        act().prop_map(CursorMessage::Act),
    ]
}

fn act() -> impl Strategy<Value = Act> {
    let coord = 0..=MAX_CURSOR_COORD;
    let point = (coord.clone(), coord);
    let scroll = -MAX_ACT_SCROLL..=MAX_ACT_SCROLL;
    (
        prop::sample::select(vec![
            ActKind::Click,
            ActKind::Down,
            ActKind::Up,
            ActKind::Drag,
            ActKind::Scroll,
            ActKind::Key,
            ActKind::KeyDown,
            ActKind::KeyUp,
            ActKind::Type,
            ActKind::TypeSecret,
            ActKind::Target,
        ]),
        proptest::option::of(point.clone()),
        proptest::option::of(prop::sample::select(vec![1u8, 2, 4])),
        proptest::option::of(1..=MAX_ACT_COUNT),
        proptest::option::of(prop::collection::vec(point, 2..=MAX_ACT_POINTS)),
        (
            proptest::option::of(scroll.clone()),
            proptest::option::of(scroll),
        ),
        proptest::option::of(
            proptest::string::string_regex(&format!("[A-Za-z0-9+]{{1,{MAX_ACT_KEYS}}}"))
                .expect("a regex"),
        ),
    )
        .prop_map(|(kind, at, button, count, path, (dx, dy), keys)| Act {
            kind,
            at,
            button,
            count,
            path,
            dx,
            dy,
            keys,
        })
}

/// Channel 4's `Act` and channel 2's `FollowAlong`: their rules.
#[test]
fn act_and_follow_along_follow_their_rules() {
    use salsa_proto::message::MessageWriter;
    let mut click = Act::new(ActKind::Click);
    click.at = Some((10, 20));
    click.button = Some(1);
    click.count = Some(2);
    let m = CursorMessage::Act(click);
    assert_eq!(m.name(), "Act");
    assert_eq!(m.msg_type(), 3);
    assert_eq!(decode_message(CURSOR, &m.encode()), Ok(Message::Cursor(m)));
    let act = |w: &mut MessageWriter| CursorMessage::decode(&w.finish());
    // Only the kind is required, and it is one of the eleven.
    assert!(act(MessageWriter::new(3).string(1, "type_secret")).is_ok());
    assert_eq!(
        act(&mut MessageWriter::new(3)),
        Err(DecodeError::MissingField)
    );
    assert_eq!(
        act(MessageWriter::new(3).string(1, "hover")),
        Err(DecodeError::InvalidValue)
    );
    // x and y come together, after missing_field.
    assert_eq!(
        act(MessageWriter::new(3).string(1, "click").uint(2, 5)),
        Err(DecodeError::InvalidValue)
    );
    assert_eq!(
        act(MessageWriter::new(3).uint(2, 5)),
        Err(DecodeError::MissingField)
    );
    for bad in [
        MessageWriter::new(3)
            .string(1, "click")
            .uint(2, 8192)
            .uint(3, 0)
            .finish(),
        MessageWriter::new(3).string(1, "click").uint(4, 3).finish(),
        MessageWriter::new(3).string(1, "type").uint(5, 0).finish(),
        MessageWriter::new(3)
            .string(1, "type")
            .uint(5, 4097)
            .finish(),
        MessageWriter::new(3)
            .string(1, "drag")
            .uints(6, &[1, 2, 3])
            .finish(),
        MessageWriter::new(3)
            .string(1, "drag")
            .uints(6, &[1, 2])
            .finish(),
        MessageWriter::new(3)
            .string(1, "drag")
            .uints(6, &[1, 2, 8192, 4])
            .finish(),
        MessageWriter::new(3)
            .string(1, "drag")
            .uints(6, &[0; 130])
            .finish(),
        MessageWriter::new(3)
            .string(1, "scroll")
            .sint(7, 8192)
            .finish(),
        MessageWriter::new(3)
            .string(1, "scroll")
            .sint(8, -8192)
            .finish(),
        MessageWriter::new(3)
            .string(1, "key")
            .string(9, "")
            .finish(),
        MessageWriter::new(3)
            .string(1, "key")
            .string(9, &"x".repeat(65))
            .finish(),
    ] {
        assert_eq!(CursorMessage::decode(&bad), Err(DecodeError::InvalidValue));
    }
    for on in [true, false] {
        let m = FeedbackMessage::FollowAlong { on };
        assert_eq!(m.name(), "FollowAlong");
        assert_eq!(
            decode_message(FEEDBACK, &m.encode()),
            Ok(Message::Feedback(m))
        );
    }
    let missing = MessageWriter::new(7).finish();
    assert_eq!(
        decode_message(FEEDBACK, &missing),
        Err(DecodeError::MissingField)
    );
    let two = MessageWriter::new(7).field(1, &[2]).finish();
    assert_eq!(
        decode_message(FEEDBACK, &two),
        Err(DecodeError::InvalidValue)
    );
}

fn display_message() -> impl Strategy<Value = DisplayMessage> {
    let reason = prop_oneof![
        Just(EpochReason::Start),
        Just(EpochReason::Resize),
        Just(EpochReason::Refresh),
        Just(EpochReason::Reset)
    ];
    let surface = 1..=u16::MAX;
    let side = 1..=MAX_SIDE;
    let coord = 0..=MAX_COORD;
    prop_oneof![
        (1..=varint::MAX, reason)
            .prop_map(|(epoch, reason)| DisplayMessage::Epoch { epoch, reason }),
        (surface.clone(), side.clone(), side.clone()).prop_map(|(surface, width, height)| {
            DisplayMessage::CreateSurface {
                surface,
                width,
                height,
            }
        }),
        (
            surface.clone(),
            prop_oneof![
                Just(CODEC_ZSTD_RAW),
                Just(CODEC_UNCOMPRESSED),
                Just(CODEC_PLANAR),
                Just(CODEC_CLEARCODEC),
                Just(CODEC_PROGRESSIVE),
                Just(CODEC_ALPHA)
            ],
            coord.clone(),
            coord.clone(),
            side.clone(),
            side.clone(),
            proptest::collection::vec(any::<u8>(), 1..64)
        )
            .prop_map(|(surface, codec, x, y, width, height, payload)| {
                DisplayMessage::Codec(Codec {
                    surface,
                    codec,
                    x,
                    y,
                    width,
                    height,
                    payload,
                })
            }),
        (
            surface.clone(),
            (coord.clone(), coord.clone(), side.clone(), side),
            surface,
            proptest::collection::vec((coord.clone(), coord), 1..=MAX_POINT_VALUES / 2)
        )
            .prop_map(|(source, (x, y, w, h), destination, points)| {
                DisplayMessage::SurfaceToSurface {
                    source,
                    rect: [x, y, w, h],
                    destination,
                    points: points.into_iter().flat_map(|(x, y)| [x, y]).collect(),
                }
            }),
        (1..=varint::MAX).prop_map(|frame| DisplayMessage::FrameBegin { frame }),
        (1..=varint::MAX).prop_map(|frame| DisplayMessage::FrameEnd { frame }),
        rdp_display_message(),
        rdp_fill_or_cache_message(),
        (
            proptest::collection::vec(any::<u8>(), 1..64),
            proptest::option::of(1..=salsa_proto::display::MAX_PACKED)
        )
            .prop_map(|(data, count)| DisplayMessage::Packed { data, count }),
    ]
}

/// The fill and cache messages: `SolidFill`, `SurfaceToCache`, `CacheToSurface` and `EvictCache`.
fn rdp_fill_or_cache_message() -> impl Strategy<Value = DisplayMessage> {
    let surface = 1..=u16::MAX;
    let slot = 1..=MAX_CACHE_SLOT;
    let rect = || (0..=MAX_COORD, 0..=MAX_COORD, 1..=MAX_SIDE, 1..=MAX_SIDE);
    prop_oneof![
        (
            surface.clone(),
            any::<[u8; 3]>(),
            proptest::collection::vec(rect(), 1..=MAX_RECT_VALUES / 4)
        )
            .prop_map(|(surface, color, rects)| DisplayMessage::SolidFill {
                surface,
                color,
                rects: rects
                    .into_iter()
                    .flat_map(|(x, y, w, h)| [x, y, w, h])
                    .collect(),
            }),
        (surface.clone(), slot.clone(), rect()).prop_map(|(surface, slot, (x, y, w, h))| {
            DisplayMessage::SurfaceToCache {
                surface,
                slot,
                rect: [x, y, w, h],
            }
        }),
        (
            slot.clone(),
            surface,
            proptest::collection::vec((0..=MAX_COORD, 0..=MAX_COORD), 1..=MAX_POINT_VALUES / 2)
        )
            .prop_map(|(slot, surface, points)| DisplayMessage::CacheToSurface {
                slot,
                surface,
                points: points.into_iter().flat_map(|(x, y)| [x, y]).collect(),
            }),
        slot.prop_map(|slot| DisplayMessage::EvictCache { slot }),
    ]
}

/// The surface display messages: `Layout`, `DeleteSurface` and `MapSurfaceToOutput`.
fn rdp_display_message() -> impl Strategy<Value = DisplayMessage> {
    let surface = 1..=u16::MAX;
    prop_oneof![
        (1..=MAX_SIDE, 1..=MAX_SIDE)
            .prop_map(|(width, height)| DisplayMessage::Layout { width, height }),
        surface
            .clone()
            .prop_map(|surface| DisplayMessage::DeleteSurface { surface }),
        (surface, 0..=MAX_COORD, 0..=MAX_COORD)
            .prop_map(|(surface, x, y)| DisplayMessage::MapSurfaceToOutput { surface, x, y }),
    ]
}

fn codec() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::string::string_regex("avc1\\.[0-9a-f]{6}").unwrap(),
        proptest::string::string_regex("av01\\.[0-2]\\.(0[0-9]|[12][0-9]|3[01])[MH]\\.(08|10|12)")
            .unwrap(),
        proptest::string::string_regex("vp09\\.0[0-3]\\.[0-9]{2}\\.(08|10|12)").unwrap(),
    ]
}

/// Any set of the codecs a viewer may name.
fn video_codecs() -> impl Strategy<Value = salsa_proto::video::VideoCodecs> {
    use salsa_proto::video::{VideoCodec, VideoCodecs};
    proptest::collection::vec(any::<bool>(), 3).prop_map(|has| {
        let codecs: Vec<VideoCodec> = VideoCodec::ALL
            .into_iter()
            .zip(has)
            .filter_map(|(c, h)| h.then_some(c))
            .collect();
        VideoCodecs::of(&codecs)
    })
}

fn video_message() -> impl Strategy<Value = VideoMessage> {
    let side = 1..=MAX_VIDEO_SIDE;
    prop_oneof![
        (
            codec(),
            side.clone(),
            side,
            0.0..=1.0f64,
            0.0..=1.0f64,
            any::<bool>()
        )
            .prop_map(|(codec, width, height, fw, fh, limited)| {
                // A picture of 1–width × 1–height.
                let scale =
                    |side: u16, f: f64| ((f64::from(side) * f).ceil() as u16).clamp(1, side);
                VideoMessage::VideoConfig(VideoConfig {
                    codec,
                    width,
                    height,
                    picture_width: scale(width, fw),
                    picture_height: scale(height, fh),
                    color: if limited {
                        VideoColor::Bt601Limited
                    } else {
                        VideoColor::Bt709Full
                    },
                })
            }),
        (
            1..=varint::MAX,
            any::<bool>(),
            any::<bool>(),
            proptest::collection::vec(any::<u8>(), 1..256),
            proptest::option::of(1..=varint::MAX)
        )
            .prop_map(|(frame, key, refine, data, after)| {
                VideoMessage::VideoFrame(VideoFrame {
                    frame,
                    key,
                    refine,
                    data,
                    after,
                    coded: None,
                })
            }),
        (
            uint(),
            (1..=MAX_VIDEO_SIDE, 1..=MAX_VIDEO_SIDE),
            (0.0..=1.0f64, 0.0..=1.0f64),
            prop_oneof![
                Just(StillReason::Join),
                Just(StillReason::Behind),
                Just(StillReason::Stills),
                Just(StillReason::Budget)
            ],
            proptest::collection::vec(any::<u8>(), 1..256)
        )
            .prop_map(|(source, surface, (fw, fh), reason, data)| {
                // An image of 1–surface_width × 1–surface_height.
                let scale =
                    |side: u16, f: f64| ((f64::from(side) * f).ceil() as u16).clamp(1, side);
                VideoMessage::Still(Still {
                    source,
                    width: scale(surface.0, fw),
                    height: scale(surface.1, fh),
                    surface_width: surface.0,
                    surface_height: surface.1,
                    reason,
                    data,
                })
            }),
    ]
}

/// `Still` (video type 3) and `Watchers` (control type 19) encode and decode, through
/// the channel decoder too, and each of their rules is refused with its code.
#[test]
fn stills_and_watchers_round_trip() {
    use salsa_proto::message::MessageWriter;
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xD9];
    for reason in [
        StillReason::Join,
        StillReason::Behind,
        StillReason::Stills,
        StillReason::Budget,
    ] {
        let m = VideoMessage::Still(Still {
            source: 42,
            width: 1280,
            height: 720,
            surface_width: 2560,
            surface_height: 1440,
            reason,
            data: jpeg.clone(),
        });
        assert_eq!(
            decode_message(VIDEO, &m.encode()),
            Ok(Message::Video(m.clone()))
        );
        assert_eq!((m.name(), m.msg_type()), ("Still", 3));
        assert_eq!(StillReason::parse(reason.as_str()), Some(reason));
    }
    // A Still's Debug gives the data's length, never its bytes.
    let still = Still {
        source: 0,
        width: 1,
        height: 1,
        surface_width: 1,
        surface_height: 1,
        reason: StillReason::Join,
        data: vec![0xAB; 5],
    };
    assert!(format!("{still:?}").contains("data_len: 5"));
    assert!(!format!("{still:?}").contains("171"));

    // Each Still rule. `still` writes width, surface_width, reason and data (when given); the
    // other fields are valid.
    let still = |width: u64, surface_width: u64, reason: &str, data: Option<&[u8]>| {
        let mut w = MessageWriter::new(3);
        w.uint(1, 7)
            .uint(2, width)
            .uint(3, 1)
            .uint(4, surface_width)
            .uint(5, 1)
            .string(6, reason);
        if let Some(data) = data {
            w.bytes(7, data);
        }
        VideoMessage::decode(&w.finish())
    };
    assert!(still(1, 2, "join", Some(&jpeg)).is_ok());
    for (got, code) in [
        (still(0, 2, "join", Some(&jpeg)), DecodeError::InvalidValue),
        (
            still(1, 8193, "join", Some(&jpeg)),
            DecodeError::InvalidValue,
        ),
        (still(2, 1, "join", Some(&jpeg)), DecodeError::InvalidValue),
        (still(1, 2, "later", Some(&jpeg)), DecodeError::InvalidValue),
        (still(1, 2, "join", Some(&[])), DecodeError::InvalidValue),
        (still(1, 2, "join", None), DecodeError::MissingField),
        // missing_field comes before the surface rule.
        (still(2, 1, "join", None), DecodeError::MissingField),
    ] {
        assert_eq!(got, Err(code));
    }

    // Watchers.
    let good = Watchers {
        count: 3,
        numbers: vec![1, 4],
        names: vec!["dev".into(), "Ann Lee".into()],
        roles: vec![Role::Controller, Role::Viewer],
        you: 4,
    };
    let m = ControlMessage::Watchers(good.clone());
    assert_eq!(
        decode_message(CONTROL, &m.encode()),
        Ok(Message::Control(m.clone()))
    );
    assert_eq!((m.name(), m.msg_type()), ("Watchers", 19));
    let encode = |w: &Watchers| ControlMessage::Watchers(w.clone()).encode();
    let raw_roles = |roles: &[&str]| {
        let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
        let mut w = MessageWriter::new(19);
        w.uint(1, 2)
            .uints(2, &[1, 2])
            .strings(3, &["a".into(), "b".into()]);
        w.strings(4, &roles).uint(5, 1);
        w.finish()
    };
    let bad = |edit: &dyn Fn(&mut Watchers)| {
        let mut w = good.clone();
        edit(&mut w);
        ControlMessage::decode(&encode(&w))
    };
    let cases: Vec<(&str, Result<ControlMessage, DecodeError>)> = vec![
        ("count 0", bad(&|w| w.count = 0)),
        (
            "no numbers",
            bad(&|w| {
                w.numbers.clear();
                w.names.clear();
                w.roles.clear();
            }),
        ),
        ("number 0", bad(&|w| w.numbers = vec![0, 4])),
        ("not increasing", bad(&|w| w.numbers = vec![4, 4])),
        ("count below listed", bad(&|w| w.count = 1)),
        ("unequal names", bad(&|w| w.names.push("x".into()))),
        ("unequal roles", bad(&|w| w.roles.truncate(1))),
        ("empty name", bad(&|w| w.names[0].clear())),
        (
            "long name",
            bad(&|w| w.names[0] = "x".repeat(MAX_WATCHER_NAME_BYTES + 1)),
        ),
        ("you not listed", bad(&|w| w.you = 2)),
        (
            "over 64",
            bad(&|w| {
                w.count = 100;
                w.numbers = (1..=65).collect();
                w.names = vec!["n".into(); 65];
                w.roles = vec![Role::Viewer; 65];
                w.you = 1;
            }),
        ),
        (
            "unknown role",
            ControlMessage::decode(&raw_roles(&["controller", "owner"])),
        ),
    ];
    for (what, got) in cases {
        assert_eq!(got, Err(DecodeError::InvalidValue), "{what}");
    }
    let mut missing = MessageWriter::new(19);
    missing
        .uint(1, 2)
        .uints(2, &[1, 2])
        .strings(3, &["a".into(), "b".into()]);
    assert_eq!(
        ControlMessage::decode(&missing.finish()),
        Err(DecodeError::MissingField)
    );
    // 64 listed of a larger count is fine.
    assert!(
        bad(&|w| {
            w.count = 100;
            w.numbers = (1..=64).collect();
            w.names = vec!["n".into(); 64];
            w.roles = vec![Role::Viewer; 64];
            w.you = 64;
        })
        .is_ok()
    );
    // Egress stills on Join and Resume.
    for egress in ["v", "rects", "passthrough", "stills"] {
        assert_eq!(Egress::parse(egress).map(Egress::as_str), Some(egress));
    }
}

proptest! {
    /// Channel 17's messages across their ranges, `egress` on `Open`, `Join` and `Resume`, and
    /// `Closed{display_failed}`, encode and decode back.
    #[test]
    fn swp_video_channel_roundtrip(
        video in video_message(),
        egress in egress(),
        target in text(63),
        session_id in text(40),
        viewer_id in text(40),
        last_seq in uint(),
    ) {
        prop_assert_eq!(decode_message(VIDEO, &video.encode()), Ok(Message::Video(video)));
        let control = [
            ControlMessage::Open(Open { target, egress: Some(egress), ..Open::default() }),
            ControlMessage::Join {
                session_id: session_id.clone(), egress: Some(egress), audio: None, pack: None,
                video: None,
            },
            ControlMessage::Resume {
                session_id, viewer_id, last_seq, egress: Some(egress), display_seq: None,
                audio: None, pack: None,
                video: None,
            },
            ControlMessage::Closed(Closed {
                reason: CloseReason::DisplayFailed,
                exit_status: None,
                exit_signal: None,
            }),
        ];
        for m in control {
            prop_assert_eq!(decode_message(CONTROL, &m.encode()), Ok(Message::Control(m)));
        }
    }

    /// The RDP messages: `Layout`, `DeleteSurface`, `MapSurfaceToOutput`, `Codec` with the
    /// uncompressed and planar codecs, `Scancode` (make codes and 0xE0xx) and `Open.size`, across
    /// their ranges, encode and decode back; values just outside them don't decode.
    #[test]
    fn swp_rdp_display_and_input_roundtrip(
        display in rdp_display_message(),
        codec in prop_oneof![Just(CODEC_UNCOMPRESSED), Just(CODEC_PLANAR)],
        rect in (0..=MAX_COORD, 0..=MAX_COORD, 1..=MAX_SIDE, 1..=MAX_SIDE),
        payload in proptest::collection::vec(any::<u8>(), 1..64),
        code in scancode(),
        down in any::<bool>(),
        size in desktop_size(),
        target in text(63),
    ) {
        prop_assert_eq!(decode_message(DISPLAY, &display.encode()), Ok(Message::Display(display)));
        let (x, y, width, height) = rect;
        let c = DisplayMessage::Codec(Codec { surface: 1, codec, x, y, width, height, payload });
        prop_assert_eq!(decode_message(DISPLAY, &c.encode()), Ok(Message::Display(c)));
        let key = InputMessage::Scancode { code, down };
        prop_assert_eq!(decode_message(INPUT, &key.encode()), Ok(Message::Input(key)));
        let open = ControlMessage::Open(Open { target: target.clone(), size: Some(size), ..Open::default() });
        prop_assert_eq!(decode_message(CONTROL, &open.encode()), Ok(Message::Control(open)));
        // Just outside: an odd width, a side under 200, and codes beyond set 1's ranges.
        for bad in [[size[0] - 1, size[1]], [size[0], MIN_DESKTOP_SIDE - 1]] {
            let open = ControlMessage::Open(Open { target: target.clone(), size: Some(bad), ..Open::default() });
            prop_assert_eq!(decode_message(CONTROL, &open.encode()), Err(DecodeError::InvalidValue));
        }
        for bad in [0, 0x80, 0xE000, 0xE080, 0xE11D] {
            let key = InputMessage::Scancode { code: bad, down };
            prop_assert_eq!(decode_message(INPUT, &key.encode()), Err(DecodeError::InvalidValue));
        }
    }

    /// The fill and cache messages: `SolidFill`, `SurfaceToCache`, `CacheToSurface`, `EvictCache`
    /// and `Codec` with the clearcodec, progressive and alpha codecs, across their ranges, encode
    /// and decode back; values just outside them don't decode.
    #[test]
    fn swp_rdp_fills_and_cache_roundtrip(
        display in rdp_fill_or_cache_message(),
        codec in prop_oneof![Just(CODEC_CLEARCODEC), Just(CODEC_PROGRESSIVE), Just(CODEC_ALPHA)],
        rect in (0..=MAX_COORD, 0..=MAX_COORD, 1..=MAX_SIDE, 1..=MAX_SIDE),
        payload in proptest::collection::vec(any::<u8>(), 1..64),
        surface in 1..=u16::MAX,
    ) {
        prop_assert_eq!(decode_message(DISPLAY, &display.encode()), Ok(Message::Display(display)));
        let (x, y, width, height) = rect;
        let c = DisplayMessage::Codec(Codec { surface, codec, x, y, width, height, payload: payload.clone() });
        prop_assert_eq!(decode_message(DISPLAY, &c.encode()), Ok(Message::Display(c)));
        // Just outside: the codec after the last, slot 0 and the slot after the last, a coordinate
        // and a side past their ranges, and a rect list one fill too long.
        let c = DisplayMessage::Codec(Codec { surface, codec: CODEC_JPEG + 1, x, y, width, height, payload });
        prop_assert_eq!(decode_message(DISPLAY, &c.encode()), Err(DecodeError::InvalidValue));
        for slot in [0, MAX_CACHE_SLOT + 1] {
            let bad = [
                DisplayMessage::SurfaceToCache { surface, slot, rect: [x, y, width, height] },
                DisplayMessage::CacheToSurface { slot, surface, points: vec![x, y] },
                DisplayMessage::EvictCache { slot },
            ];
            for m in bad {
                prop_assert_eq!(decode_message(DISPLAY, &m.encode()), Err(DecodeError::InvalidValue));
            }
        }
        let bad = [
            DisplayMessage::SolidFill { surface, color: [1, 2, 3], rects: vec![MAX_COORD + 1, y, width, height] },
            DisplayMessage::SolidFill { surface, color: [1, 2, 3], rects: vec![x, y, width, MAX_SIDE + 1] },
            DisplayMessage::SolidFill { surface, color: [1, 2, 3], rects: [x, y, width, height].repeat(MAX_RECT_VALUES / 4 + 1) },
            DisplayMessage::SurfaceToCache { surface, slot: 1, rect: [x, y, 0, height] },
            DisplayMessage::CacheToSurface { slot: 1, surface, points: vec![x, MAX_COORD + 1] },
        ];
        for m in bad {
            prop_assert_eq!(decode_message(DISPLAY, &m.encode()), Err(DecodeError::InvalidValue));
        }
    }

    /// `Packed` and `pack` in `Open`, `Join` and
    /// `Resume`: encode and decode back; an empty `data`, a missing one and any `pack` but `zstd`
    /// don't decode.
    #[test]
    fn swp_packed_roundtrip(data in proptest::collection::vec(any::<u8>(), 1..256), session_id in text(40)) {
        let m = DisplayMessage::Packed { data: data.clone(), count: None };
        prop_assert_eq!(decode_message(DISPLAY, &m.encode()), Ok(Message::Display(m)));
        // With a count it carries that many messages; none and too many don't decode.
        let many = DisplayMessage::Packed { data: data.clone(), count: Some(7) };
        prop_assert_eq!(decode_message(DISPLAY, &many.encode()), Ok(Message::Display(many)));
        for count in [0, salsa_proto::display::MAX_PACKED + 1] {
            let bad = DisplayMessage::Packed { data: data.clone(), count: Some(count) };
            prop_assert_eq!(decode_message(DISPLAY, &bad.encode()), Err(DecodeError::InvalidValue));
        }
        let empty = DisplayMessage::Packed { data: vec![], count: None };
        prop_assert_eq!(decode_message(DISPLAY, &empty.encode()), Err(DecodeError::InvalidValue));
        let missing = salsa_proto::message::MessageWriter::new(14).finish();
        prop_assert_eq!(decode_message(DISPLAY, &missing), Err(DecodeError::MissingField));
        prop_assert_eq!(Pack::parse("zstd"), Some(Pack::Zstd));
        prop_assert_eq!(Pack::Zstd.as_str(), "zstd");
        let pack = Some(Pack::Zstd);
        let control = [
            ControlMessage::Open(Open { target: "dev-rdp".into(), pack, ..Open::default() }),
            ControlMessage::Join { session_id: session_id.clone(), egress: None, audio: None, pack, video: None },
            ControlMessage::Resume {
                session_id: session_id.clone(), viewer_id: "v".into(), last_seq: 0, egress: None,
                display_seq: None, audio: None, pack,
                video: None,
            },
        ];
        for m in control {
            prop_assert_eq!(decode_message(CONTROL, &m.encode()), Ok(Message::Control(m)));
        }
        for (ty, tag) in [(6, 11), (10, 4), (12, 7)] {
            let mut w = salsa_proto::message::MessageWriter::new(ty);
            match ty {
                6 => { w.string(1, "dev-rdp"); }
                10 => { w.string(1, &session_id); }
                _ => { w.string(1, &session_id).string(2, "v").uint(3, 0); }
            }
            let bad = w.string(tag, "deflate").finish();
            prop_assert_eq!(decode_message(CONTROL, &bad), Err(DecodeError::InvalidValue));
        }
    }

    /// `Egress::Passthrough` in `Open`, `Join` and `Resume`; channel 2's registry with
    /// `Presented` across its range, and the values outside it refused.
    #[test]
    fn swp_passthrough_and_feedback_roundtrip(
        target in text(63),
        session_id in text(40),
        viewer_id in text(40),
        last_seq in uint(),
        frame in 1..=varint::MAX,
    ) {
        let egress = Some(Egress::Passthrough);
        prop_assert_eq!(Egress::parse("passthrough"), Some(Egress::Passthrough));
        prop_assert_eq!(Egress::Passthrough.as_str(), "passthrough");
        let control = [
            ControlMessage::Open(Open { target, egress, ..Open::default() }),
            ControlMessage::Join { session_id: session_id.clone(), egress, audio: None, pack: None, video: None },
            ControlMessage::Resume {
                session_id, viewer_id, last_seq, egress, display_seq: None, audio: None, pack: None,
                video: None,
            },
        ];
        for m in control {
            prop_assert_eq!(decode_message(CONTROL, &m.encode()), Ok(Message::Control(m)));
        }
        prop_assert_eq!(name(FEEDBACK), "feedback");
        let presented = FeedbackMessage::Presented { frame };
        prop_assert_eq!(
            decode_message(FEEDBACK, &presented.encode()),
            Ok(Message::Feedback(presented.clone()))
        );
        // The same bytes mean nothing on another channel's registry.
        prop_assert_ne!(
            decode_message(INPUT, &presented.encode()),
            Ok(Message::Feedback(presented))
        );
        let zero = salsa_proto::message::MessageWriter::new(1).uint(1, 0).finish();
        prop_assert_eq!(decode_message(FEEDBACK, &zero), Err(DecodeError::InvalidValue));
        let missing = salsa_proto::message::MessageWriter::new(1).finish();
        prop_assert_eq!(decode_message(FEEDBACK, &missing), Err(DecodeError::MissingField));
        // Types 2-4 are taken (`Received`, `Visibility`, `Lost`), so 63 stands for the unknown.
        let unknown = salsa_proto::message::MessageWriter::new(63).uint(1, frame).finish();
        prop_assert_eq!(decode_message(FEEDBACK, &unknown), Err(DecodeError::UnknownMessageType));
    }

    /// Channel 2's `Received`, `Visibility` in each state and `Lost` round-trip, and
    /// `Visibility` refuses another state; `Resume.display_seq` and `Resumed.display_seq` round-trip,
    /// are optional and refuse 0; `Closed` takes `display_lost`.
    #[test]
    fn swp_feedback_and_resume_roundtrip(
        session_id in text(40),
        viewer_id in text(40),
        last_seq in uint(),
        channel in uint(),
        frame in 1..=varint::MAX,
        display_seq in proptest::option::of(1..=varint::MAX),
        role in role(),
    ) {
        use salsa_proto::feedback::Visibility;
        use salsa_proto::message::MessageWriter;
        let feedback = [
            FeedbackMessage::Received { frame, held_ms: None },
            FeedbackMessage::Received { frame, held_ms: Some(1) },
            FeedbackMessage::Received { frame, held_ms: Some(salsa_proto::feedback::MAX_RECEIVED_HELD_MS) },
            FeedbackMessage::Visibility { state: Visibility::Visible },
            FeedbackMessage::Visibility { state: Visibility::Hidden },
            FeedbackMessage::Visibility { state: Visibility::Away },
            FeedbackMessage::Lost,
        ];
        for m in feedback {
            prop_assert_eq!(decode_message(FEEDBACK, &m.encode()), Ok(Message::Feedback(m)));
        }
        for ms in [0, u64::from(salsa_proto::feedback::MAX_RECEIVED_HELD_MS) + 1] {
            let held = MessageWriter::new(2).uint(1, frame).uint(2, ms).finish();
            prop_assert_eq!(decode_message(FEEDBACK, &held), Err(DecodeError::InvalidValue));
        }
        let asleep = MessageWriter::new(3).string(1, "asleep").finish();
        prop_assert_eq!(decode_message(FEEDBACK, &asleep), Err(DecodeError::InvalidValue));
        let stateless = MessageWriter::new(3).finish();
        prop_assert_eq!(decode_message(FEEDBACK, &stateless), Err(DecodeError::MissingField));
        let zero = MessageWriter::new(2).uint(1, 0).finish();
        prop_assert_eq!(decode_message(FEEDBACK, &zero), Err(DecodeError::InvalidValue));
        let missing = MessageWriter::new(2).finish();
        prop_assert_eq!(decode_message(FEEDBACK, &missing), Err(DecodeError::MissingField));

        let control = [
            ControlMessage::Resume {
                session_id: session_id.clone(),
                viewer_id: viewer_id.clone(),
                last_seq,
                egress: Some(Egress::Passthrough),
                display_seq,
                audio: None, pack: None,
                video: None,
            },
            ControlMessage::Resumed { session_id: session_id.clone(), channel, role, display_seq },
            ControlMessage::Closed(Closed {
                reason: CloseReason::DisplayLost,
                exit_status: None,
                exit_signal: None,
            }),
            // An admin turned the person off.
            ControlMessage::Closed(Closed {
                reason: CloseReason::Revoked,
                exit_status: None,
                exit_signal: None,
            }),
            // The access sweep: the opener may no longer use the target.
            ControlMessage::Closed(Closed {
                reason: CloseReason::AccessRevoked,
                exit_status: None,
                exit_signal: None,
            }),
        ];
        for m in control {
            prop_assert_eq!(decode_message(CONTROL, &m.encode()), Ok(Message::Control(m)));
        }
        prop_assert_eq!(CloseReason::parse("display_lost"), Some(CloseReason::DisplayLost));
        prop_assert_eq!(CloseReason::parse("revoked"), Some(CloseReason::Revoked));
        prop_assert_eq!(
            CloseReason::parse("access_revoked"),
            Some(CloseReason::AccessRevoked)
        );
        prop_assert_eq!(
            CloseReason::parse("ended_by_admin"),
            Some(CloseReason::EndedByAdmin)
        );
        prop_assert_eq!(
            CloseReason::parse("store_lost"),
            Some(CloseReason::StoreLost)
        );
        prop_assert_eq!(
            CloseReason::parse("signed_in_elsewhere"),
            Some(CloseReason::SignedInElsewhere)
        );
        prop_assert_eq!(CloseReason::parse("node_lost"), Some(CloseReason::NodeLost));
        prop_assert_eq!(
            CloseReason::parse("target_removed"),
            Some(CloseReason::TargetRemoved)
        );
        let resume_zero = MessageWriter::new(12)
            .string(1, &session_id)
            .string(2, &viewer_id)
            .uint(3, last_seq)
            .string(4, "passthrough")
            .uint(5, 0)
            .finish();
        prop_assert_eq!(decode_message(CONTROL, &resume_zero), Err(DecodeError::InvalidValue));
        let resumed_zero = MessageWriter::new(13)
            .string(1, &session_id)
            .uint(2, channel)
            .string(3, role.as_str())
            .uint(4, 0)
            .finish();
        prop_assert_eq!(decode_message(CONTROL, &resumed_zero), Err(DecodeError::InvalidValue));
    }

    /// Every message of channels 1, 4 and 16 encodes and decodes back, across their value ranges.
    #[test]
    fn swp_display_channels_roundtrip(
        input in input_message(),
        cursor in cursor_message(),
        display in display_message(),
    ) {
        prop_assert_eq!(decode_message(INPUT, &input.encode()), Ok(Message::Input(input)));
        prop_assert_eq!(decode_message(CURSOR, &cursor.encode()), Ok(Message::Cursor(cursor)));
        prop_assert_eq!(decode_message(DISPLAY, &display.encode()), Ok(Message::Display(display)));
    }

    #[test]
    fn swp_roundtrip_proptest(
        message in control_message(),
        terminal in terminal_message(),
        frames in proptest::collection::vec(frame(), 0..8),
    ) {
        // Messages.
        let payload = message.encode();
        prop_assert_eq!(
            decode_message(CONTROL, &payload),
            Ok(Message::Control(message.clone()))
        );
        prop_assert_eq!(
            decode_message(TERMINAL, &terminal.encode()),
            Ok(Message::Terminal(terminal))
        );
        // Frame sequences.
        let mut wire = Vec::new();
        for f in &frames {
            f.encode(&mut wire);
        }
        prop_assert_eq!(decode_frames(&wire), Ok(frames));
        // A message split into frames reassembles to itself.
        let mut wire = Vec::new();
        encode_message(CONTROL, &payload, &mut wire);
        let mut r = Reassembler::default();
        let mut whole = None;
        for f in decode_frames(&wire).unwrap() {
            prop_assert!(whole.is_none());
            whole = r.push(f).unwrap();
        }
        prop_assert_eq!(whole, Some(payload));
    }

    #[test]
    fn varint_roundtrip(value in uint()) {
        let mut out = Vec::new();
        varint::encode(value, &mut out);
        prop_assert_eq!(out.len(), varint::encoded_len(value));
        prop_assert_eq!(varint::decode(&out), Ok((value, out.len())));
    }

    #[test]
    fn long_messages_split_and_reassemble(len in 0..(3 * MAX_FRAME_PAYLOAD), channel in uint()) {
        let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let mut wire = Vec::new();
        encode_message(channel, &payload, &mut wire);
        let frames = decode_frames(&wire).unwrap();
        prop_assert_eq!(frames.len(), len.div_ceil(MAX_FRAME_PAYLOAD).max(1));
        let mut r = Reassembler::default();
        let mut whole = None;
        for f in frames {
            whole = r.push(f).unwrap();
        }
        prop_assert_eq!(whole, Some(payload));
    }

    #[test]
    fn decoders_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = decode_frames(&bytes);
        let _ = decode_message(CONTROL, &bytes);
        let _ = decode_message(TERMINAL, &bytes);
        let _ = decode_message(INPUT, &bytes);
        let _ = decode_message(CURSOR, &bytes);
        let _ = decode_message(DISPLAY, &bytes);
    }
}

/// Channel 7's `OpusFrame` carries one packet, and the packet before it as
/// `red`; `seq` 0, an empty or 1,276-byte packet is `invalid_value`; no `opus` is `missing_field`.
#[test]
fn opus_frame_carries_one_packet_and_its_red_copy() {
    use salsa_proto::audio::{AudioMessage, MAX_OPUS_PACKET, OpusFrame};
    use salsa_proto::channel::AUDIO;
    use salsa_proto::message::MessageWriter;
    for red in [None, Some(vec![0xfc, 1, 2]), Some(vec![7; MAX_OPUS_PACKET])] {
        let m = AudioMessage::OpusFrame(OpusFrame {
            seq: 2,
            opus: vec![0xfc; MAX_OPUS_PACKET],
            red,
        });
        assert_eq!(decode_message(AUDIO, &m.encode()), Ok(Message::Audio(m)));
    }
    let frame = |seq: u64, opus: &[u8], red: Option<&[u8]>| {
        let mut w = MessageWriter::new(1);
        w.uint(1, seq).bytes(2, opus);
        if let Some(red) = red {
            w.bytes(3, red);
        }
        decode_message(AUDIO, &w.finish())
    };
    let long = vec![1; MAX_OPUS_PACKET + 1];
    assert_eq!(frame(0, &[1], None), Err(DecodeError::InvalidValue));
    assert_eq!(frame(1, &[], None), Err(DecodeError::InvalidValue));
    assert_eq!(frame(1, &long, None), Err(DecodeError::InvalidValue));
    assert_eq!(frame(1, &[1], Some(&[])), Err(DecodeError::InvalidValue));
    assert_eq!(frame(1, &[1], Some(&long)), Err(DecodeError::InvalidValue));
    let missing = MessageWriter::new(1).uint(1, 1).finish();
    assert_eq!(
        decode_message(AUDIO, &missing),
        Err(DecodeError::MissingField)
    );
    let unseq = MessageWriter::new(1).bytes(2, &[1]).finish();
    assert_eq!(
        decode_message(AUDIO, &unseq),
        Err(DecodeError::MissingField)
    );
    let unknown = MessageWriter::new(63).finish();
    assert_eq!(
        decode_message(AUDIO, &unknown),
        Err(DecodeError::UnknownMessageType)
    );
    // Its Debug prints sizes, not the packets.
    let debug = format!(
        "{:?}",
        OpusFrame {
            seq: 3,
            opus: vec![0xab; 9],
            red: None
        }
    );
    assert!(
        debug.contains("seq: 3") && !debug.contains("171"),
        "{debug}"
    );
}

/// AAC passthrough: channel 7's `AacFrame` (type 2) carries one raw access unit and its
/// AudioSpecificConfig; `seq` 0, an empty or 1,537-byte unit, and a config of 1 or 17 bytes are
/// `invalid_value`; no `config` is `missing_field`.
#[test]
fn aac_frame_carries_one_access_unit_and_its_config() {
    use salsa_proto::audio::{
        AacFrame, AudioMessage, MAX_AAC_CONFIG, MAX_AAC_FRAME, aac_lc_config,
    };
    use salsa_proto::channel::AUDIO;
    use salsa_proto::message::MessageWriter;
    for (aac, config) in [
        (vec![0x21], vec![0x12, 0x10]),
        (vec![0x21; MAX_AAC_FRAME], vec![0x12; MAX_AAC_CONFIG]),
    ] {
        let m = AudioMessage::AacFrame(AacFrame {
            seq: 7,
            aac,
            config,
        });
        assert_eq!(decode_message(AUDIO, &m.encode()), Ok(Message::Audio(m)));
    }
    let frame = |seq: u64, aac: &[u8], config: Option<&[u8]>| {
        let mut w = MessageWriter::new(2);
        w.uint(1, seq).bytes(2, aac);
        if let Some(config) = config {
            w.bytes(3, config);
        }
        decode_message(AUDIO, &w.finish())
    };
    let asc: &[u8] = &[0x12, 0x10];
    assert!(frame(1, &[1], Some(asc)).is_ok());
    assert_eq!(frame(0, &[1], Some(asc)), Err(DecodeError::InvalidValue));
    assert_eq!(frame(1, &[], Some(asc)), Err(DecodeError::InvalidValue));
    let long = vec![1; MAX_AAC_FRAME + 1];
    assert_eq!(frame(1, &long, Some(asc)), Err(DecodeError::InvalidValue));
    assert_eq!(
        frame(1, &[1], Some(&[0x12])),
        Err(DecodeError::InvalidValue)
    );
    let config = vec![1; MAX_AAC_CONFIG + 1];
    assert_eq!(
        frame(1, &[1], Some(&config)),
        Err(DecodeError::InvalidValue)
    );
    assert_eq!(frame(1, &[1], None), Err(DecodeError::MissingField));
    // The config of AAC-LC: Windows' 44.1 kHz stereo is 12 10; 48 kHz mono 11 88.
    assert_eq!(aac_lc_config(44_100, 2), Some([0x12, 0x10]));
    assert_eq!(aac_lc_config(48_000, 1), Some([0x11, 0x88]));
    assert_eq!(aac_lc_config(8_000, 2), Some([0x15, 0x90]));
    assert_eq!(aac_lc_config(44_000, 2), None);
    assert_eq!(aac_lc_config(44_100, 6), None);
    // Its Debug prints sizes, not the sound.
    let debug = format!(
        "{:?}",
        AacFrame {
            seq: 3,
            aac: vec![0xab; 9],
            config: vec![0x12, 0x10],
        }
    );
    assert!(
        debug.contains("aac: 9") && !debug.contains("171"),
        "{debug}"
    );
}

/// `audio` on `Open` (tag 9), `Join` (3) and `Resume` (6) is `opus`, or
/// (AAC passthrough) `aac`.
#[test]
fn attachments_ask_for_opus_audio() {
    use salsa_proto::message::MessageWriter;
    assert_eq!(AudioCodec::parse("opus"), Some(AudioCodec::Opus));
    assert_eq!(AudioCodec::Opus.as_str(), "opus");
    assert_eq!(AudioCodec::parse("aac"), Some(AudioCodec::Aac));
    assert_eq!(AudioCodec::Aac.as_str(), "aac");
    for audio in [None, Some(AudioCodec::Opus), Some(AudioCodec::Aac)] {
        let control = [
            ControlMessage::Open(Open {
                target: "dev-rdp".into(),
                audio,
                ..Open::default()
            }),
            ControlMessage::Join {
                session_id: "s".into(),
                egress: None,
                audio,
                pack: None,
                video: None,
            },
            ControlMessage::Resume {
                session_id: "s".into(),
                viewer_id: "v".into(),
                last_seq: 0,
                egress: None,
                display_seq: None,
                audio,
                pack: None,
                video: None,
            },
        ];
        for m in control {
            assert_eq!(
                decode_message(CONTROL, &m.encode()),
                Ok(Message::Control(m))
            );
        }
    }
    // Absent is None: an Open without it decodes as before.
    let open = MessageWriter::new(6).string(1, "dev-rdp").finish();
    let Ok(ControlMessage::Open(o)) = ControlMessage::decode(&open) else {
        panic!("an Open without audio didn't decode");
    };
    assert_eq!(o.audio, None);
    // Any other codec is refused, on each of the three.
    for (ty, tag, head) in [
        (6u64, 9u64, &[(1u64, "dev-rdp")][..]),
        (10, 3, &[(1, "s")][..]),
        (12, 6, &[(1, "s"), (2, "v")][..]),
    ] {
        for codec in ["AAC", "", "Opus", "pcm", "mp4a.40.2"] {
            let mut w = MessageWriter::new(ty);
            for (t, v) in head {
                w.string(*t, v);
            }
            if ty == 12 {
                w.uint(3, 0);
            }
            w.string(tag, codec);
            assert_eq!(
                ControlMessage::decode(&w.finish()),
                Err(DecodeError::InvalidValue),
                "type {ty} {codec:?}"
            );
        }
    }
}

/// `Pointer.seq` (tag 5) is optional and at least 1; without it the bytes
/// are as they were before the field.
#[test]
fn pointer_seq_is_optional_and_never_zero() {
    use salsa_proto::message::MessageWriter;
    let numbered = InputMessage::Pointer(Pointer {
        x: 10,
        y: 20,
        buttons: 1,
        wheel: None,
        seq: Some(7),
        relative: None,
    });
    assert_eq!(
        decode_message(INPUT, &numbered.encode()),
        Ok(Message::Input(numbered))
    );
    let plain = InputMessage::Pointer(Pointer {
        x: 10,
        y: 20,
        buttons: 0,
        wheel: Some(Wheel::Up),
        seq: None,
        relative: None,
    });
    let without_seq = MessageWriter::new(1)
        .uint(1, 10)
        .uint(2, 20)
        .uint(3, 0)
        .uint(4, 1)
        .finish();
    assert_eq!(plain.encode(), without_seq);
    assert_eq!(InputMessage::decode(&without_seq), Ok(plain));
    let zero = MessageWriter::new(1)
        .uint(1, 10)
        .uint(2, 20)
        .uint(3, 0)
        .uint(5, 0)
        .finish();
    assert_eq!(InputMessage::decode(&zero), Err(DecodeError::InvalidValue));
}

/// Channel 2's `AudioDelay` carries 0–2,000 ms.
#[test]
fn audio_delay_carries_milliseconds_to_2000() {
    use salsa_proto::feedback::MAX_AUDIO_DELAY_MS;
    use salsa_proto::message::MessageWriter;
    assert_eq!(MAX_AUDIO_DELAY_MS, 2000);
    for ms in [0, 85, 2000] {
        let m = FeedbackMessage::AudioDelay { ms };
        assert_eq!(
            decode_message(FEEDBACK, &m.encode()),
            Ok(Message::Feedback(m))
        );
    }
    let over = MessageWriter::new(5).uint(1, 2001).finish();
    assert_eq!(
        decode_message(FEEDBACK, &over),
        Err(DecodeError::InvalidValue)
    );
    let missing = MessageWriter::new(5).finish();
    assert_eq!(
        decode_message(FEEDBACK, &missing),
        Err(DecodeError::MissingField)
    );
}

/// A datagram is exactly one whole frame, flags 0, of at most 1,000 bytes.
#[test]
fn datagrams_hold_exactly_one_whole_frame() {
    use salsa_proto::frame::{
        DatagramError, MAX_DATAGRAM, decode_datagram, encode_datagram, encoded_message_len,
    };
    assert_eq!(MAX_DATAGRAM, 1000);
    let d = encode_datagram(INPUT, &[1, 2, 3]);
    assert_eq!(d, [1, 0, 3, 1, 2, 3]);
    assert_eq!(decode_datagram(&d), Ok(Frame::whole(INPUT, vec![1, 2, 3])));
    // Truncated, a flag set (MORE or reserved), trailing bytes.
    assert_eq!(
        decode_datagram(&d[..5]),
        Err(DatagramError::Frame(DecodeError::Truncated))
    );
    assert_eq!(
        decode_datagram(&[1, FLAG_MORE, 1, 9]),
        Err(DatagramError::More)
    );
    assert_eq!(
        decode_datagram(&[1, 0x02, 1, 9]),
        Err(DatagramError::Frame(DecodeError::ReservedFlags))
    );
    let mut trailing = d.clone();
    trailing.push(0);
    assert_eq!(decode_datagram(&trailing), Err(DatagramError::Trailing));
    let mut two = d.clone();
    two.extend_from_slice(&d);
    assert_eq!(decode_datagram(&two), Err(DatagramError::Trailing));
    // Exactly 1,000 bytes is taken; 1,001 isn't.
    let fits = MAX_DATAGRAM - encoded_message_len(INPUT, 0) - 1;
    assert_eq!(encoded_message_len(INPUT, fits), MAX_DATAGRAM);
    let at = encode_datagram(INPUT, &vec![0; fits]);
    assert_eq!(at.len(), MAX_DATAGRAM);
    assert!(decode_datagram(&at).is_ok());
    let over = encode_datagram(INPUT, &vec![0; fits + 1]);
    assert_eq!(over.len(), MAX_DATAGRAM + 1);
    assert_eq!(
        decode_datagram(&over),
        Err(DatagramError::TooLarge(MAX_DATAGRAM + 1))
    );
}

#[test]
fn lease_request_fields_round_trip() {
    use salsa_proto::message::MessageWriter;
    // With and without the request, every kind, and the reason's bounds.
    let reasons = [
        "x".to_owned(),
        "Sign in, please".to_owned(),
        "é".repeat(250),
    ];
    for kind in RequestKind::ALL {
        assert_eq!(RequestKind::parse(kind.as_str()), Some(kind));
        for reason in &reasons {
            assert!(reason.len() <= MAX_REQUEST_REASON_BYTES);
            let m = ControlMessage::Lease {
                state: LeaseState::Paused,
                role: Role::Viewer,
                request: Some(kind),
                reason: Some(reason.clone()),
            };
            assert_eq!(ControlMessage::decode(&m.encode()), Ok(m.clone()));
        }
    }
    let bare = ControlMessage::Lease {
        state: LeaseState::Agent,
        role: Role::Controller,
        request: None,
        reason: None,
    };
    assert_eq!(ControlMessage::decode(&bare.encode()), Ok(bare.clone()));
    let lease = |request: Option<&str>, reason: Option<&str>| {
        let mut w = MessageWriter::new(18);
        w.string(1, "paused").string(2, "viewer");
        if let Some(r) = request {
            w.string(3, r);
        }
        if let Some(r) = reason {
            w.string(4, r);
        }
        ControlMessage::decode(&w.finish())
    };
    assert!(lease(Some("login"), Some("ok")).is_ok());
    assert_eq!(
        lease(Some("2fa"), Some(&"a".repeat(500))).map(|_| ()),
        Ok(())
    );
    // An unknown kind, an empty or 501-byte reason, one without the other: invalid_value.
    for (request, reason) in [
        (Some("sms"), Some("ok")),
        (Some("login"), Some("")),
        (Some("login"), Some(&*"a".repeat(501))),
        (Some("login"), None),
        (None, Some("ok")),
    ] {
        assert_eq!(
            lease(request, reason),
            Err(DecodeError::InvalidValue),
            "{request:?} {reason:?}"
        );
    }
    // missing_field comes before the pair rule.
    let mut w = MessageWriter::new(18);
    w.string(1, "paused").string(3, "login");
    assert_eq!(
        ControlMessage::decode(&w.finish()),
        Err(DecodeError::MissingField)
    );
}
