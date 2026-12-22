use std::path::{Path, PathBuf};

use salsa_proto::display::{
    CODEC_AVC420, CODEC_AVC444V2, CODEC_CLEARCODEC, CODEC_JPEG, CODEC_PLANAR, CODEC_PROGRESSIVE,
    CODEC_ZSTD_RAW, Codec, CodecPart, DisplayMessage,
};

use super::{FIRST_DATA, Packer, WINDOW_LOG};

/// The browser's side: one zstd stream, each `Packed`'s data pushed as it comes, which must give
/// back exactly its message there and then.
struct Unpacker(zstd::stream::raw::Decoder<'static>);

impl Unpacker {
    fn new() -> Self {
        let mut d = zstd::stream::raw::Decoder::new().unwrap();
        // The browser refuses a window over 1 MiB; this one is 256 KiB.
        zstd::stream::raw::Operation::reinit(&mut d).unwrap();
        Self(d)
    }

    fn unpack(&mut self, packed: &[u8]) -> Vec<u8> {
        let DisplayMessage::Packed { data } = DisplayMessage::decode(packed).unwrap() else {
            panic!("not a Packed");
        };
        let mut out = vec![0; 2 << 20];
        let mut input = zstd::stream::raw::InBuffer::around(&data);
        let mut output = zstd::stream::raw::OutBuffer::around(&mut out[..]);
        while input.pos() < data.len() {
            zstd::stream::raw::Operation::run(&mut self.0, &mut input, &mut output).unwrap();
        }
        let n = output.pos();
        out.truncate(n);
        out
    }
}

fn codec(codec: u64, payload: Vec<u8>) -> Vec<u8> {
    DisplayMessage::Codec(Codec {
        surface: 1,
        codec,
        x: 0,
        y: 0,
        width: 64,
        height: 64,
        payload,
    })
    .encode()
}

/// What `pack` packs: RDP's codecs without an entropy coder that spans payloads, Progressive
/// too, as a `Codec` or a `CodecPart`; never H.264, zstd-raw, or anything else.
#[test]
fn pack_packs_the_codecs_that_repeat_and_nothing_else() {
    let mut packer = Packer::new().unwrap();
    let clear = codec(CODEC_CLEARCODEC, b"glyph ".repeat(200));
    let packed = packer.pack(&clear).unwrap().expect("ClearCodec is packed");
    assert!(
        packed.len() < clear.len() / 10,
        "{} of {}",
        packed.len(),
        clear.len()
    );
    let part = |codec: u64, payload: Vec<u8>| {
        DisplayMessage::CodecPart(CodecPart { codec, payload }).encode()
    };
    assert!(
        packer
            .pack(&part(CODEC_PLANAR, vec![7; 4000]))
            .unwrap()
            .is_some()
    );
    for m in [
        part(CODEC_AVC444V2, vec![0, 0, 0, 1, 0x65]),
        codec(CODEC_AVC420, vec![0, 0, 0, 1, 0x65]),
        codec(CODEC_ZSTD_RAW, vec![0x28, 0xb5, 0x2f, 0xfd]),
        // Tight's JPEG has its own entropy coder.
        codec(CODEC_JPEG, vec![0xff, 0xd8, 0xff, 0xc0]),
        DisplayMessage::FrameEnd { frame: 3 }.encode(),
        DisplayMessage::EvictCache { slot: 2 }.encode(),
        vec![3, 0xff],
    ] {
        assert_eq!(packer.pack(&m).unwrap(), None, "{m:02x?}");
    }
    assert!(
        packer
            .pack(&codec(CODEC_PROGRESSIVE, vec![1; 40]))
            .unwrap()
            .is_some()
    );
}

/// Each `Packed` unpacks, as it comes, to exactly its message, and a payload repeated later in
/// the stream costs a few bytes: the stream spans messages, as ZGFX's history did. The frame's
/// header states the window the browser checks.
#[test]
fn pack_each_message_unpacks_whole_as_it_comes() {
    let mut packer = Packer::new().unwrap();
    let mut unpacker = Unpacker::new();
    let tile: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
    let messages = [
        codec(CODEC_CLEARCODEC, tile.clone()),
        codec(CODEC_CLEARCODEC, b"a".to_vec()),
        codec(CODEC_PROGRESSIVE, tile.iter().rev().copied().collect()),
        codec(CODEC_CLEARCODEC, tile.clone()),
    ];
    let mut sizes = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        let packed = packer.pack(m).unwrap().unwrap();
        if i == 0 {
            let DisplayMessage::Packed { data } = DisplayMessage::decode(&packed).unwrap() else {
                unreachable!()
            };
            // Magic, then a descriptor with no single segment: the window is 2^(10 + exponent).
            assert_eq!(&data[..4], &[0x28, 0xb5, 0x2f, 0xfd]);
            assert_eq!(data[4] & 0x20, 0, "not single-segment");
            assert_eq!(u32::from(data[5] >> 3) + 10, WINDOW_LOG);
        }
        assert_eq!(&unpacker.unpack(&packed), m, "message {i}");
        sizes.push(packed.len());
    }
    assert!(
        sizes[3] < 40,
        "the repeated tile packs to {} bytes",
        sizes[3]
    );
}

/// The stream's first `Packed` carries at least [`FIRST_DATA`] bytes, which the browser's
/// decoder needs to read the frame's header, however well its message packs (the packer sends a
/// first message that packs shorter as it is, and starts again: no `Codec` does, so this pins
/// the shapes that come nearest); once started, the stream packs messages of any size.
#[test]
fn pack_starts_the_stream_with_a_packed_the_browser_reads_at_once() {
    for len in [1, 2, 16, 200, 3000, 60_000] {
        for byte in [0, 7] {
            let mut packer = Packer::new().unwrap();
            let mut unpacker = Unpacker::new();
            let m = codec(CODEC_CLEARCODEC, vec![byte; len]);
            let packed = packer.pack(&m).unwrap().expect("a Codec starts the stream");
            let DisplayMessage::Packed { data } = DisplayMessage::decode(&packed).unwrap() else {
                unreachable!()
            };
            assert!(
                data.len() >= FIRST_DATA,
                "{len} × {byte}: {} bytes",
                data.len()
            );
            assert_eq!(unpacker.unpack(&packed), m);
            let again = packer.pack(&m).unwrap().unwrap();
            assert!(
                again.len() < 16,
                "{len} × {byte} again: {} bytes",
                again.len()
            );
            assert_eq!(unpacker.unpack(&again), m);
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/rdp/gfx/hosts")
        .join(name)
}

/// Windows Server 2025's drag and Text fixtures, as a session translates them: packed, the drag's
/// stream is under half its size and the Text one's under 60 % (700,738 bytes to 335,217, and
/// 1,324,572 to 723,323), each under the bytes Windows sent (its ZGFX: 380,756 and 948,878),
/// of which the browser got 1.4 to 1.8 times before. Each message still unpacks whole.
#[test]
fn pack_windows_streams_to_under_what_windows_sent() {
    for (name, most_percent) in [
        ("server2025-drag-text.sgfx", 50),
        ("server2025-text.sgfx", 60),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let swp = dir.path().join("out.swpd");
        let replay = salsa_devkit::gfx::Replay {
            file: fixture(name),
            swp: Some(swp.clone()),
            ..Default::default()
        };
        salsa_devkit::gfx::run(&replay).unwrap();
        let file = std::fs::read(&swp).unwrap();
        let messages = salsa_devkit::gfx::read_swpd(&file).unwrap();
        let mut packer = Packer::new().unwrap();
        let mut unpacker = Unpacker::new();
        let (mut raw, mut sent) = (0, 0);
        for m in messages {
            raw += m.len();
            match packer.pack(m).unwrap() {
                Some(packed) => {
                    assert_eq!(unpacker.unpack(&packed), m);
                    sent += packed.len();
                }
                None => sent += m.len(),
            }
        }
        let wire = std::fs::metadata(fixture(name)).unwrap().len() as usize;
        eprintln!("{name}: {raw} bytes, {sent} packed; Windows sent {wire}");
        assert!(sent * 100 < raw * most_percent, "{sent} of {raw}");
        assert!(sent < wire, "{sent} packed, against Windows' {wire}");
    }
}
