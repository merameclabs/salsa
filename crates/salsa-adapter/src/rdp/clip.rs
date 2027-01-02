//! An RDP session's clipboard: the CLIPRDR static channel, through
//! `ironrdp-cliprdr`: text, and the rich clipboard's HTML and images.
//!
//! - **The channel exists only when the target's policy allows a direction**, of the clipboard or
//!   of files. With neither, [`Clip::processor`] gives none: the connector attaches no CLIPRDR
//!   channel, and no CLIPRDR byte is ever parsed.
//! - **Files are [`super::clip_files`]'s**, on the same channel: where the target's `files` allow
//!   none, the general capabilities carry no file or lock flag, and a file request is answered as
//!   a failure. What follows here is the rest.
//! - **Text, HTML and images.** The formats offered or asked for are `CF_UNICODETEXT`, "HTML Format" (CF_HTML) when the
//!   policy takes HTML, and `CF_DIB` when it takes images; a request for another format is
//!   answered as a failure.
//! - **The rich clipboard's formats are made and read here, in the sandbox:** the HTML is
//!   sanitized both ways ([`crate::clip_html`]: no UNC path, no `file:`, nothing that fetches or
//!   acts), and the image is a PNG for the edge and a `CF_DIB` for the server
//!   ([`crate::clip_image`], with its bounds). The controller's HTML is sanitized as it comes,
//!   and its image made a DIB only when the server asks for it.
//! - **To the target:** the controller's text is kept, advertised in a format list, and handed
//!   over when the server asks for it: UTF-16LE, a lone LF as CR LF, cut at a NUL, and
//!   NUL-terminated. From the advertisement until the server's answer, or [`HOLD`], the
//!   controller's keys wait ([`super::keys::Controls`]): the paste's keystroke follows the text.
//!   A text that comes meanwhile waits behind those keys, so the hold is never stretched, and only
//!   the answer to the newest list ends it.
//!   Before the channel is ready the text waits for the server to ask for the format list, no key
//!   is held, and a text still unadvertised [`UNSUPPORTED_AFTER`] it came gets one `unsupported`
//!   notice.
//! - **From the target:** on a format list with a format the policy takes, when it allows
//!   `from_remote`, the data of each is asked for in turn (text, HTML, then the image: one
//!   request at a time, as a response doesn't name its format), decoded (text: UTF-16LE up to
//!   its first NUL, CR LF to LF) and handed to the edge in one message, which decides it: text
//!   alone as plain text, more as a rich clip. A newer list while one is fetched starts over,
//!   and the answer to the request in flight is dropped. With `from_remote` false no data is
//!   asked for, and the list gets a `policy` notice instead; so does a list of formats the
//!   policy refuses alone.
//! - **What the server can make the adapter hold:** [`Guard`] reads each chunk's header before
//!   IronRDP reassembles anything, and drops a message declared larger than the policy's
//!   formats need ([`max_message`]: [`MAX_MESSAGE`] for text), with a `size` notice. Each
//!   format's data is then bounded on its own ([`MAX_DATA`], [`MAX_HTML_DATA`],
//!   [`crate::clip_image::MAX_DIB`]).
//!
//! The backend ([`Backend`]) only notes what the channel heard; [`Clip::heard`] acts on it once
//! the processor is free again. No text is logged, and every copy this module keeps is zeroized.
//! The data response's bytes are handed to IronRDP, which encodes and drops them as its own,
//! out of reach, as the transport's buffers are.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_cliprdr::CliprdrClient;
use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags,
    FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataRequest,
    FormatDataResponse, LockDataId, OwnedFormatDataResponse,
};
use ironrdp_pdu::input::fast_path::FastPathInputEvent;
use ironrdp_svc::{SvcMessage, SvcProcessor as _};
use salsa_ipc::{
    ClipBytes, ClipDirection, ClipFormat, ClipReason, ClipText, ClipboardPolicy, FilesPolicy,
    FromAdapter, MAX_CLIPBOARD_TEXT, RichClip,
};
use zeroize::Zeroizing;

use super::clip_files::{self, ClipFiles, waits_notice};
use super::keys::Controls;
use super::offered::{Offers, Reader};
use crate::clip_html;
use crate::clip_image::{self, ImageError};
use crate::clipnote::Refusals;
use crate::recorder::lock;

/// How long the controller's keys wait for the server's answer to an advertisement.
pub const HOLD: Duration = Duration::from_millis(1000);
/// A text still unadvertised this long after it came gets its `unsupported` notice.
pub const UNSUPPORTED_AFTER: Duration = Duration::from_secs(2);
/// The largest format data the adapter decodes: 1 MiB of text as UTF-16LE, and its NUL.
pub const MAX_DATA: usize = 2 * MAX_CLIPBOARD_TEXT as usize + 2;
/// The largest clipboard-channel message IronRDP may reassemble on a target whose policy takes
/// text alone: [`MAX_DATA`] and CLIPRDR's 8-byte header.
pub const MAX_MESSAGE: usize = MAX_DATA + 8;
/// The largest "HTML Format" data the adapter reads: its header and a document around a fragment
/// of at most 1 MiB, as Word's copies carry their styles.
pub const MAX_HTML_DATA: usize = 4 * MAX_CLIPBOARD_TEXT as usize;

/// The largest clipboard-channel message IronRDP may reassemble under `policy`: the largest data
/// of a format it takes, and CLIPRDR's header.
pub fn max_message(policy: &ClipboardPolicy) -> usize {
    max_data(policy) + 8
}

/// The largest format data the backend copies under `policy`.
fn max_data(policy: &ClipboardPolicy) -> usize {
    let mut max = MAX_DATA;
    if policy.html {
        max = max.max(MAX_HTML_DATA);
    }
    if policy.image {
        max = max.max(clip_image::MAX_DIB);
    }
    max
}

/// Text: `CF_UNICODETEXT`.
const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;
/// An image: `CF_DIB`, which Windows makes from any bitmap on its clipboard.
const DIB: ClipboardFormatId = ClipboardFormatId::CF_DIB;
/// The id this client gives "HTML Format" in its format lists: a registered format's (0xC000 on).
const HTML_ID: u32 = 0xC0A0;
/// The registered format's name, as Windows and browsers know it.
const HTML_NAME: &str = "HTML Format";

/// Whether `clip` is the edge's clear of a holder's text: an empty text, and nothing else.
pub fn is_clear(clip: &RichClip) -> bool {
    clip.text.as_ref().is_some_and(ClipText::is_empty) && !clip.is_rich()
}

/// A format the adapter asks the server for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Text,
    /// "HTML Format", by the server's id for it.
    Html(ClipboardFormatId),
    Image,
    /// The list of the files copied there, by the server's id for it.
    Files(ClipboardFormatId),
}

impl Want {
    fn id(self) -> ClipboardFormatId {
        match self {
            Self::Text => TEXT,
            Self::Html(id) | Self::Files(id) => id,
            Self::Image => DIB,
        }
    }

    fn format(self) -> ClipFormat {
        match self {
            // A file list that can't be had has its own notice, and none of these.
            Self::Text | Self::Files(_) => ClipFormat::Text,
            Self::Html(_) => ClipFormat::Html,
            Self::Image => ClipFormat::Image,
        }
    }
}

/// Why an image can't cross: `size` over [`clip_image`]'s bounds, else `unsupported`.
fn image_reason(e: ImageError) -> ClipReason {
    match e {
        ImageError::TooLarge => ClipReason::Size,
        ImageError::Unsupported | ImageError::Malformed => ClipReason::Unsupported,
    }
}

/// The server's copy, fetched a format at a time.
#[derive(Debug, Default)]
struct Fetch {
    /// The format asked for and not answered yet.
    asked: Option<Want>,
    /// The formats to ask for after it.
    wants: std::collections::VecDeque<Want>,
    got: RichClip,
    /// The first format that didn't cross, and why: its notice goes with what did.
    refused: Option<(ClipReason, ClipFormat)>,
}

impl Fetch {
    /// `want`'s data didn't cross, for `reason`: the first such is the notice's.
    fn refuse(&mut self, reason: ClipReason, want: Want) {
        self.refused.get_or_insert((reason, want.format()));
    }
}

/// What the channel heard, for [`Clip::heard`].
enum Heard {
    /// Monitor Ready: the server asks for the client's format list.
    RequestFormatList,
    /// The server answered a format list of ours.
    ListAnswered,
    /// The server's clipboard changed: whether its formats include `CF_UNICODETEXT` and
    /// `CF_DIB`, and its ids for "HTML Format" and a list of files.
    RemoteCopy {
        text: bool,
        html: Option<ClipboardFormatId>,
        image: bool,
        files: Option<ClipboardFormatId>,
    },
    /// The server asks for the client's data in this format.
    DataRequest(ClipboardFormatId),
    /// The server's data, as it came, or `None` for a failed response.
    Data(Option<Zeroizing<Vec<u8>>>),
    /// The server's data was over what the policy's formats need, and wasn't copied.
    DataTooLarge,
    /// What the server's capabilities and the client's have in common.
    Negotiated(ClipboardGeneralCapabilityFlags),
    /// The channel is open.
    Ready,
    /// The files copied on the server, and the lock on them.
    Files(Vec<FileDescriptor>, Option<u32>),
    /// The server asks for a file's size or bytes.
    FileRequest(FileContentsRequest),
    /// The server's answer to such a request of the client's, by its stream id.
    FileData(u32, Option<Vec<u8>>),
    /// The server locked what the client offers, or let it go.
    Lock(u32),
    Unlock(u32),
    /// The client's own locks that IronRDP let go of.
    Released(Vec<u32>),
}

/// The channel's backend: it notes what it hears, and holds no clipboard of its own.
struct Backend {
    heard: Arc<Mutex<Vec<Heard>>>,
    /// The most format data it copies: [`max_data`] of the policy.
    max_data: usize,
    /// What the channel announces for files ([`ClipFiles::capabilities`]).
    files: ClipboardGeneralCapabilityFlags,
}

/// Counts, never content.
impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backend")
            .field("heard", &lock(&self.heard).len())
            .finish()
    }
}

ironrdp_core::impl_as_any!(Backend);

impl Backend {
    fn note(&self, heard: Heard) {
        lock(&self.heard).push(heard);
    }
}

impl CliprdrBackend for Backend {
    /// No file ever crosses: the crate sends this path with its capabilities, and it is empty.
    fn temporary_directory(&self) -> &str {
        ""
    }

    /// Long format names, and what the target's `files` setting allows.
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES | self.files
    }

    fn on_ready(&mut self) {
        self.note(Heard::Ready);
    }

    fn on_request_format_list(&mut self) {
        self.note(Heard::RequestFormatList);
    }

    fn on_format_list_response(&mut self, _ok: bool) {
        self.note(Heard::ListAnswered);
    }

    fn on_process_negotiated_capabilities(&mut self, caps: ClipboardGeneralCapabilityFlags) {
        self.note(Heard::Negotiated(caps));
    }

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        let text = available_formats.iter().any(|f| f.id() == TEXT);
        let image = available_formats.iter().any(|f| f.id() == DIB);
        let html = available_formats
            .iter()
            .find(|f| f.id().is_registered() && f.name().is_some_and(|n| n.value() == HTML_NAME))
            .map(ClipboardFormat::id);
        let list = ClipboardFormatName::FILE_LIST;
        let files = available_formats
            .iter()
            .find(|f| f.name().is_some_and(|n| n.value() == list.value()))
            .map(ClipboardFormat::id);
        self.note(Heard::RemoteCopy {
            text,
            html,
            image,
            files,
        });
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.note(Heard::DataRequest(request.format));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let heard = if response.is_error() {
            Heard::Data(None)
        } else if response.data().len() > self.max_data {
            Heard::DataTooLarge
        } else {
            Heard::Data(Some(Zeroizing::new(response.data().to_vec())))
        };
        self.note(heard);
    }

    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        self.note(Heard::FileRequest(request));
    }

    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let data = (!response.is_error()).then(|| response.data().to_vec());
        self.note(Heard::FileData(response.stream_id(), data));
    }

    fn on_lock(&mut self, id: LockDataId) {
        self.note(Heard::Lock(id.0));
    }

    fn on_unlock(&mut self, id: LockDataId) {
        self.note(Heard::Unlock(id.0));
    }

    fn on_remote_file_list(&mut self, files: &[FileDescriptor], lock: Option<u32>) {
        self.note(Heard::Files(files.to_vec(), lock));
    }

    fn on_outgoing_locks_cleared(&mut self, ids: &[LockDataId]) {
        self.note(Heard::Released(ids.iter().map(|id| id.0).collect()));
    }
}

/// What the session does next for the clipboard.
#[derive(Default)]
pub struct Did {
    /// For the server, on the clipboard channel, in order.
    pub server: Vec<SvcMessage>,
    /// For the edge: the target's text, and the adapter's own refusals.
    pub edge: Vec<FromAdapter>,
    /// An advertisement went out: the controller's keys wait for its answer until this.
    pub hold_until: Option<Instant>,
    /// What was pasted has to wait: the paste's keystroke is dropped, if it comes before this.
    pub drop_paste: Option<Instant>,
    /// The server answered the newest advertisement, and every one before it: the keys that
    /// waited go now. An answer to an older list, with a newer one out, isn't this.
    pub answered: bool,
}

impl Did {
    /// Queues what the processor made for the server. An error is logged as `what`, and nothing
    /// is queued: `false`.
    pub fn queue<M, E>(&mut self, made: Result<M, E>, what: &str) -> bool
    where
        M: Into<Vec<SvcMessage>>,
        E: std::fmt::Display,
    {
        match made {
            Ok(messages) => {
                self.server.extend(messages.into());
                true
            }
            Err(e) => {
                tracing::debug!(error = %e, "{what}");
                false
            }
        }
    }
}

impl std::fmt::Debug for Did {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Did")
            .field("server", &self.server.len())
            .field("edge", &self.edge)
            .field("hold_until", &self.hold_until)
            .field("drop_paste", &self.drop_paste)
            .field("answered", &self.answered)
            .finish()
    }
}

/// What goes when the keys' hold ends ([`Clip::resume`]), in order.
#[derive(Debug)]
pub enum Resumed {
    /// Keys that waited.
    Keys(Vec<FastPathInputEvent>),
    /// A text that waited behind them, advertised: its messages and notices. Its hold has begun
    /// already, and it answers nothing.
    Clip(Did),
}

/// The session's clipboard.
pub struct Clip {
    policy: ClipboardPolicy,
    heard: Arc<Mutex<Vec<Heard>>>,
    /// The controller's last clipboard (its HTML sanitized), kept to answer the server's
    /// requests for it.
    text: Option<RichClip>,
    /// The kept text has been in no format list yet, since it came.
    unadvertised: Option<Instant>,
    /// The controller's clipboard that waits for a download from the server's to end.
    waits: Option<RichClip>,
    /// The person heard that, since the download began.
    told_waits: bool,
    /// Format lists sent and not answered yet. The server answers them in order, so the newest
    /// is answered when none is left.
    unanswered: u32,
    refusals: Refusals,
    /// The server's copy being fetched.
    fetch: Option<Fetch>,
    /// Answers to come to requests of a fetch that a newer copy replaced: dropped.
    stale: u32,
    files: ClipFiles,
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clip")
            .field("policy", &self.policy)
            .field("text", &self.text)
            .field("unadvertised", &self.unadvertised)
            .field("unanswered", &self.unanswered)
            .finish_non_exhaustive()
    }
}

impl Clip {
    pub fn new(policy: ClipboardPolicy) -> Self {
        Self {
            policy,
            heard: Arc::default(),
            text: None,
            unadvertised: None,
            waits: None,
            told_waits: false,
            unanswered: 0,
            refusals: Refusals::default(),
            fetch: None,
            stale: 0,
            files: ClipFiles::new(FilesPolicy::default()),
        }
    }

    /// The clipboard with files on it too, in the directions `files` allows.
    pub fn with_files(mut self, files: FilesPolicy) -> Self {
        self.files = ClipFiles::new(files);
        self
    }

    /// An ARC reconnect ([`super::reconnect`]): what the old channel owed goes (lists not
    /// answered, a fetch, the answers to drop). The kept clipboard stays, and the new channel's
    /// start advertises it, as it does an offer of files.
    pub fn reconnected(&mut self, offers: &mut Offers<Reader>, now: Instant) -> Did {
        lock(&self.heard).clear();
        self.unanswered = 0;
        self.fetch = None;
        self.stale = 0;
        self.text = self.waits.take().or(self.text.take());
        self.files.reconnected(offers, now)
    }

    /// The largest clipboard-channel message its [`Guard`] lets IronRDP reassemble.
    pub fn max_message(&self) -> usize {
        let most = max_message(&self.policy);
        if self.files.any() {
            most.max(clip_files::MAX_LIST_MESSAGE)
        } else {
            most
        }
    }

    /// The CLIPRDR processor to attach to the connection: none when neither the policy nor the
    /// `files` setting allows a direction.
    pub fn processor(&self) -> Option<CliprdrClient> {
        (self.policy.any() || self.files.any()).then(|| {
            self.files.processor(Box::new(Backend {
                heard: self.heard.clone(),
                max_data: max_data(&self.policy),
                files: self.files.capabilities(),
            }))
        })
    }

    /// The controller's clipboard, which the edge allowed: kept (its HTML sanitized, the
    /// formats the policy refuses left out), and advertised if the channel is ready. `cliprdr`
    /// is the session's processor, if it has one.
    pub fn text(
        &mut self,
        cliprdr: Option<&mut CliprdrClient>,
        mut clip: RichClip,
        now: Instant,
    ) -> Did {
        let mut did = Did::default();
        if !self.policy.to_remote {
            // The edge refuses these itself; one that came anyway goes nowhere.
            return did;
        }
        if !self.policy.html {
            clip.html = None;
        }
        if !self.policy.image {
            clip.png = None;
        }
        if let Some(html) = clip.html.take() {
            let clean = clip_html::sanitize(html.as_str());
            clip.html = (!clean.is_empty() && clean.len() <= MAX_CLIPBOARD_TEXT as usize)
                .then(|| ClipText::new(clean));
        }
        // An image beyond the DIB's bounds (a 5K screenshot) is never offered: it is left out
        // here, from its header, and the controller is told; the rest of the paste goes on.
        if let Some(Err(e)) = clip
            .png
            .as_ref()
            .map(|p| clip_image::check_png(p.as_slice()))
        {
            tracing::debug!(error = ?e, "the controller's image isn't one to carry");
            clip.png = None;
            did.edge.extend(self.refusals.refused(
                ClipDirection::ToRemote,
                image_reason(e),
                ClipFormat::Image,
                now,
            ));
        }
        if clip.is_empty() {
            // Nothing of it is left to offer: the server's clipboard keeps what it had.
            return did;
        }
        if self.files.reading() {
            // A clear has nothing of the controller's to take away there: the host's copy took its
            // place.
            let waits = (!is_clear(&clip)).then_some(clip);
            if waits.is_some() && !std::mem::replace(&mut self.told_waits, true) {
                did.edge.push(waits_notice("what you paste goes"));
            }
            did.drop_paste = waits.is_some().then(|| now + HOLD);
            self.files.outwaited(&mut did);
            self.waits = waits;
            return did;
        }
        self.text = Some(clip);
        self.files.replaced(&mut did);
        match cliprdr {
            Some(cliprdr) if cliprdr.is_ready() => {
                self.unadvertised = None;
                if self.advertise(cliprdr, &mut did) {
                    did.hold_until = Some(now + HOLD);
                }
            }
            // Not ready yet, or never: it waits for the server to ask, and no key is held.
            _ => self.unadvertised = Some(now),
        }
        did
    }

    /// The keys' hold is over (the newest list's answer came, or [`HOLD`] passed): what waited,
    /// in the order it goes. Keys go, up to a text that waited behind them; that text is then
    /// advertised, and holds the keys after it in turn. With no hold begun, the rest goes on.
    pub fn resume(
        &mut self,
        controls: &mut Controls,
        mut cliprdr: Option<&mut CliprdrClient>,
        now: Instant,
    ) -> Vec<Resumed> {
        let mut out = Vec::new();
        loop {
            let keys = controls.resume();
            if !keys.is_empty() {
                out.push(Resumed::Keys(keys));
            }
            let Some(text) = controls.take_text() else {
                return out;
            };
            let mut did = self.text(cliprdr.as_deref_mut(), text, now);
            if let Some(until) = did.hold_until {
                controls.hold(until);
            }
            // Taken: the paste's keys may go in this loop, and a second drop would eat the next.
            if let Some(until) = did.drop_paste.take() {
                controls.drop_paste(until);
            }
            out.push(Resumed::Clip(did));
            if controls.hold_deadline().is_some() {
                return out;
            }
        }
    }

    /// Puts the kept text's format (or none) in a format list. An empty text (the edge's clear
    /// of a holder's text) is none: the server's clipboard is empty at once, with no request to
    /// wait for.
    fn advertise(&mut self, cliprdr: &mut CliprdrClient, did: &mut Did) -> bool {
        let mut formats = Vec::new();
        if let Some(clip) = self.text.as_ref().filter(|_| self.policy.to_remote) {
            if clip.text.as_ref().is_some_and(|t| !t.is_empty()) {
                formats.push(ClipboardFormat::new(TEXT));
            }
            if clip.html.is_some() {
                formats.push(
                    ClipboardFormat::new(ClipboardFormatId::new(HTML_ID))
                        .with_name(ironrdp_cliprdr::pdu::ClipboardFormatName::new(HTML_NAME)),
                );
            }
            if clip.png.is_some() {
                formats.push(ClipboardFormat::new(DIB));
            }
        }
        let sent = did.queue(
            cliprdr.initiate_copy(&formats),
            "the clipboard's format list",
        );
        self.unanswered += u32::from(sent);
        sent
    }

    /// Acts on what the channel heard since the last call: after every PDU the processor took.
    pub fn heard(
        &mut self,
        cliprdr: &mut CliprdrClient,
        offers: &Offers<Reader>,
        now: Instant,
    ) -> Did {
        let mut did = Did::default();
        let heard = std::mem::take(&mut *lock(&self.heard));
        for h in heard {
            match h {
                // The channel's start: the client's capabilities and its first format list, with
                // the text that waited, if one did.
                Heard::RequestFormatList => {
                    // The channel (re)starts: no list of before is answered on it now.
                    self.unanswered = 0;
                    if self.advertise(cliprdr, &mut did) && self.text.is_some() {
                        self.unadvertised = None;
                    }
                }
                Heard::ListAnswered => {
                    self.unanswered = self.unanswered.saturating_sub(1);
                    did.answered |= self.unanswered == 0;
                }
                Heard::RemoteCopy {
                    text,
                    html,
                    image,
                    files,
                } => {
                    // The server's clipboard is its own now: the kept clipboard is no longer
                    // asked for.
                    self.text = None;
                    self.waits = None;
                    self.unadvertised = None;
                    // A request of an older copy's still out (whatever this copy holds): its
                    // answer is dropped.
                    if self.fetch.take().is_some_and(|f| f.asked.is_some()) {
                        self.stale += 1;
                    }
                    self.files.superseded(&mut did);
                    let files = files.filter(|_| self.files.takes_copies());
                    let clip = text || html.is_some() || image;
                    if !clip && files.is_none() {
                        continue;
                    }
                    let mut wants = std::collections::VecDeque::new();
                    if text {
                        wants.push_back(Want::Text);
                    }
                    if let Some(id) = html.filter(|_| self.policy.html) {
                        wants.push_back(Want::Html(id));
                    }
                    if image && self.policy.image {
                        wants.push_back(Want::Image);
                    }
                    // On a target with files alone, what else is copied there is nobody's loss.
                    let refused = clip && (!self.policy.from_remote || wants.is_empty());
                    if refused && self.policy.any() {
                        let format = if text || !self.policy.from_remote {
                            ClipFormat::Text
                        } else if image {
                            ClipFormat::Image
                        } else {
                            ClipFormat::Html
                        };
                        did.edge.extend(self.refusals.refused(
                            ClipDirection::FromRemote,
                            ClipReason::Policy,
                            format,
                            now,
                        ));
                    }
                    if !self.policy.from_remote {
                        wants.clear();
                    }
                    wants.extend(files.map(Want::Files));
                    if !wants.is_empty() && cliprdr.is_ready() {
                        self.fetch = Some(Fetch {
                            wants,
                            ..Fetch::default()
                        });
                        self.ask_next(cliprdr, &mut did, now);
                    }
                }
                Heard::DataRequest(format) => {
                    let response = match self.text.as_ref().filter(|_| self.policy.to_remote) {
                        Some(clip) => match respond(clip, format) {
                            Ok(response) => response,
                            // The image's header passed, its pixels didn't: the controller
                            // hears why the paste had no image.
                            Err(e) => {
                                did.edge.extend(self.refusals.refused(
                                    ClipDirection::ToRemote,
                                    image_reason(e),
                                    ClipFormat::Image,
                                    now,
                                ));
                                OwnedFormatDataResponse::new_error()
                            }
                        },
                        None => OwnedFormatDataResponse::new_error(),
                    };
                    did.queue(
                        cliprdr.submit_format_data(response),
                        "the clipboard's data response",
                    );
                }
                Heard::Data(data) => self.answered(cliprdr, Some(data), &mut did, now),
                Heard::DataTooLarge => self.answered(cliprdr, None, &mut did, now),
                Heard::Negotiated(caps) => self.files.negotiated(caps),
                Heard::Ready => {
                    if self.files.opened(cliprdr, offers, &mut did) {
                        self.text = None;
                        self.unadvertised = None;
                        self.unanswered += 1;
                    }
                }
                Heard::Files(list, lock) => {
                    if self.stale > 0 {
                        self.stale -= 1;
                    } else if let Some(Want::Files(_)) =
                        self.fetch.as_mut().and_then(|f| f.asked.take())
                    {
                        self.files.copied(list, lock, &mut did, now);
                        self.ask_next(cliprdr, &mut did, now);
                    }
                }
                Heard::FileRequest(request) => {
                    self.files.requested(cliprdr, offers, &request, &mut did);
                }
                Heard::FileData(stream, data) => {
                    self.files.answered(cliprdr, stream, data, &mut did, now);
                }
                Heard::Lock(id) => self.files.locked(cliprdr, id),
                Heard::Unlock(id) => self.files.unlocked(id, &mut did),
                Heard::Released(ids) => self.files.released(&ids, &mut did),
            }
        }
        did
    }

    /// The page's `offer` is for the clipboard: its files take the place of what was there.
    pub fn offer(
        &mut self,
        cliprdr: Option<&mut CliprdrClient>,
        offers: &Offers<Reader>,
        offer: u64,
        now: Instant,
    ) -> Did {
        let mut did = Did::default();
        self.waits = None;
        if self.files.offer(cliprdr, offers, offer, &mut did) {
            self.text = None;
            self.unadvertised = None;
            self.unanswered += 1;
            // A paste's keys follow the list, as they do a text's.
            did.hold_until = Some(now + HOLD);
        } else if self.files.reading() {
            did.drop_paste = Some(now + HOLD);
        }
        did
    }

    /// The page's `offer` is withdrawn: the server's clipboard is emptied if it is there.
    pub fn offer_ended(&mut self, cliprdr: Option<&mut CliprdrClient>, offer: u64) -> Did {
        let mut did = Did::default();
        if self.files.ended(offer)
            && let Some(cliprdr) = cliprdr
        {
            self.advertise(cliprdr, &mut did);
        }
        did
    }

    /// The files' half, for what the clipboard's other formats have no part in.
    pub fn files(&mut self) -> &mut ClipFiles {
        &mut self.files
    }

    /// The files' timers.
    pub fn files_tick(
        &mut self,
        mut cliprdr: Option<&mut CliprdrClient>,
        offers: &Offers<Reader>,
        now: Instant,
    ) -> Did {
        let mut did = Did::default();
        self.files.tick(cliprdr.as_deref_mut(), &mut did, now);
        if self.files.over(&mut did, now) {
            self.told_waits = false;
            let went = match (self.waits.take(), self.files.waited()) {
                (Some(text), _) => self.text(cliprdr.as_deref_mut(), text, now),
                (None, Some(offer)) => self.offer(cliprdr.as_deref_mut(), offers, offer, now),
                (None, None) => Did::default(),
            };
            // No key waits for it: the paste it came with is long over.
            did.server.extend(went.server);
            did.edge.extend(went.edge);
        }
        // IronRDP forgets a lock of the server's it saw no use of: the server hasn't let it go.
        lock(&self.heard).retain(|h| !matches!(h, Heard::Unlock(_)));
        if let Some(cliprdr) = cliprdr {
            let heard = self.heard(cliprdr, offers, now);
            did.server.extend(heard.server);
            did.edge.extend(heard.edge);
            did.answered |= heard.answered;
        }
        did
    }

    /// The server answered a request: `None` for data too large to copy, `Some(None)` for a
    /// failed response. The answer goes in the fetch, and the next format is asked for; after
    /// the last, what came goes to the edge.
    fn answered(
        &mut self,
        cliprdr: &mut CliprdrClient,
        data: Option<Option<Zeroizing<Vec<u8>>>>,
        did: &mut Did,
        now: Instant,
    ) {
        if self.stale > 0 {
            self.stale -= 1;
            return;
        }
        // Asked for only when the policy allows it; the edge decides again.
        let Some(fetch) = self.fetch.as_mut() else {
            if data.is_none() {
                did.edge.extend(self.too_large(now));
            }
            return;
        };
        let Some(want) = fetch.asked.take() else {
            return;
        };
        match (want, data) {
            // No list: its copy is nothing to the edge.
            (Want::Files(_), _) => {}
            (_, None) => fetch.refuse(ClipReason::Size, want),
            (_, Some(None)) => {}
            (Want::Text, Some(Some(data))) => {
                if data.len() > MAX_DATA {
                    fetch.refuse(ClipReason::Size, want);
                } else {
                    let text = from_unicodetext(&data);
                    if text.len() > MAX_CLIPBOARD_TEXT as usize {
                        fetch.refuse(ClipReason::Size, want);
                    } else if !text.is_empty() {
                        fetch.got.text = Some(text);
                    }
                }
            }
            (Want::Html(_), Some(Some(data))) => {
                if data.len() > MAX_HTML_DATA {
                    fetch.refuse(ClipReason::Size, want);
                } else if let Some(mut html) = clip_html::from_cf_html(&data) {
                    let clean = clip_html::sanitize(&html);
                    zeroize::Zeroize::zeroize(&mut html);
                    if clean.len() > MAX_CLIPBOARD_TEXT as usize {
                        fetch.refuse(ClipReason::Size, want);
                    } else if !clean.is_empty() {
                        fetch.got.html = Some(ClipText::new(clean));
                    }
                }
            }
            (Want::Image, Some(Some(data))) => match clip_image::dib_to_png(&data) {
                Ok(png) => fetch.got.png = Some(ClipBytes::new(png)),
                Err(e) => {
                    tracing::debug!(error = ?e, "the target's image isn't one to carry");
                    fetch.refuse(image_reason(e), want);
                }
            },
        }
        self.ask_next(cliprdr, did, now);
    }

    /// Asks for the fetch's next format; or, with none left, hands what came to the edge.
    fn ask_next(&mut self, cliprdr: &mut CliprdrClient, did: &mut Did, now: Instant) {
        let Some(fetch) = self.fetch.as_mut() else {
            return;
        };
        while let Some(want) = fetch.wants.pop_front() {
            if did.queue(
                cliprdr.initiate_paste(want.id()),
                "the clipboard's data request",
            ) {
                fetch.asked = Some(want);
                return;
            }
        }
        let Some(fetch) = self.fetch.take() else {
            return;
        };
        let clip = fetch.got;
        // A format that didn't cross is named, whether or not the rest does.
        if let Some((reason, format)) = fetch.refused {
            did.edge.extend(
                self.refusals
                    .refused(ClipDirection::FromRemote, reason, format, now),
            );
        }
        if clip.is_rich() {
            did.edge.push(FromAdapter::RichClipboard { clip });
        } else if let Some(text) = clip.text.clone() {
            did.edge.push(FromAdapter::Clipboard { text });
        }
    }

    /// The server's data was too large to carry: its `size` notice, at most one a second, naming
    /// the format being fetched (text if none is).
    pub fn too_large(&mut self, now: Instant) -> Option<FromAdapter> {
        let asked = self.fetch.as_ref().and_then(|f| f.asked);
        if let (Some(Want::Files(_)), 0) = (asked, self.stale) {
            return Some(ClipFiles::too_many());
        }
        let format = asked.map_or(ClipFormat::Text, Want::format);
        self.refusals
            .refused(ClipDirection::FromRemote, ClipReason::Size, format, now)
    }

    /// When [`Self::tick`] has something to do, if ever.
    pub fn deadline(&self) -> Option<Instant> {
        self.unadvertised.map(|since| since + UNSUPPORTED_AFTER)
    }

    /// A text that has waited [`UNSUPPORTED_AFTER`] for a channel that isn't ready: its one
    /// `unsupported` notice. The text is kept, in case the server asks after all.
    pub fn tick(&mut self, now: Instant) -> Option<FromAdapter> {
        let since = self.unadvertised?;
        if now.duration_since(since) < UNSUPPORTED_AFTER {
            return None;
        }
        self.unadvertised = None;
        let format = self
            .text
            .as_ref()
            .map_or(ClipFormat::Text, ClipFormat::named);
        self.refusals.refused(
            ClipDirection::ToRemote,
            ClipReason::Unsupported,
            format,
            now,
        )
    }
}

/// The answer to the server's request for `format` of the controller's `clip`, or why its image
/// can't be made a DIB.
fn respond(
    clip: &RichClip,
    format: ClipboardFormatId,
) -> Result<OwnedFormatDataResponse, ImageError> {
    Ok(if format == TEXT {
        match clip.text.as_ref().filter(|t| !t.is_empty()) {
            Some(text) => {
                let mut data = to_unicodetext(text.as_str());
                OwnedFormatDataResponse::new_data(std::mem::take(&mut *data))
            }
            None => OwnedFormatDataResponse::new_error(),
        }
    } else if format.value() == HTML_ID {
        match &clip.html {
            Some(html) => OwnedFormatDataResponse::new_data(clip_html::to_cf_html(html.as_str())),
            None => OwnedFormatDataResponse::new_error(),
        }
    } else if format == DIB {
        match clip
            .png
            .as_ref()
            .map(|p| clip_image::png_to_dib(p.as_slice()))
        {
            Some(Ok(mut dib)) => OwnedFormatDataResponse::new_data(std::mem::take(&mut *dib)),
            Some(Err(e)) => {
                tracing::debug!(error = ?e, "the controller's image isn't one to carry");
                return Err(e);
            }
            None => OwnedFormatDataResponse::new_error(),
        }
    } else {
        OwnedFormatDataResponse::new_error()
    })
}

/// `text` as `CF_UNICODETEXT`: UTF-16LE, a lone LF as CR LF, cut at a NUL, and NUL-terminated,
/// in one allocation.
pub fn to_unicodetext(text: &str) -> Zeroizing<Vec<u8>> {
    let text = text.split('\0').next().unwrap_or_default();
    let mut units = 1;
    let mut after_cr = false;
    for c in text.chars() {
        units += c.len_utf16() + usize::from(c == '\n' && !after_cr);
        after_cr = c == '\r';
    }
    let mut out = Zeroizing::new(Vec::with_capacity(units * 2));
    let mut after_cr = false;
    let mut buf = [0u16; 2];
    for c in text.chars() {
        if c == '\n' && !after_cr {
            out.extend_from_slice(&u16::from(b'\r').to_le_bytes());
        }
        for unit in c.encode_utf16(&mut buf) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        after_cr = c == '\r';
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// `CF_UNICODETEXT` data as text: UTF-16LE up to its first NUL, CR LF as LF, a lone surrogate as
/// U+FFFD, in one allocation of the text's exact size.
pub fn from_unicodetext(data: &[u8]) -> ClipText {
    let chars = || {
        let units = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .take_while(|unit| *unit != 0);
        let mut chars = char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .peekable();
        std::iter::from_fn(move || {
            let c = chars.next()?;
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next()
            } else {
                Some(c)
            }
        })
    };
    let mut out = String::with_capacity(chars().map(char::len_utf8).sum());
    out.extend(chars());
    ClipText::new(out)
}

/// What [`Guard::admit`] says of one X.224 frame from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// For IronRDP.
    Pass,
    /// A chunk of a message already refused: dropped.
    Drop,
    /// The first chunk of a message declared over the guard's most: dropped, with the rest of it.
    /// `data_response` says it was a format data response, which must still be answered for.
    TooLarge { data_response: bool },
    /// The message outgrew what its first chunk declared: the server broke the protocol.
    Violation,
}

/// A failed format data response, as the processor takes it: `CB_FORMAT_DATA_RESPONSE` with
/// `CB_RESPONSE_FAIL` and no data. Fed in place of one too large to read, so that the request it
/// answers isn't left waiting.
pub const FAILED_DATA_RESPONSE: [u8; 8] = [0x05, 0x00, 0x02, 0x00, 0, 0, 0, 0];

/// Bounds what the server can make IronRDP's reassembly hold on the clipboard channel: the
/// channel PDU header of each chunk is read before IronRDP sees it.
#[derive(Debug)]
pub struct Guard {
    channel_id: u16,
    /// The largest message let through: [`max_message`] of the policy.
    max: usize,
    /// Bytes of the message in progress.
    received: usize,
    /// A message's first chunk came, and not yet its last.
    open: bool,
    /// The message in progress was refused: its chunks are dropped through the last.
    dropping: bool,
}

impl Guard {
    /// A guard for the clipboard's static channel, letting through messages of up to `max`
    /// bytes ([`Clip::max_message`]).
    pub fn new(channel_id: u16, max: usize) -> Self {
        Self {
            channel_id,
            max,
            received: 0,
            open: false,
            dropping: false,
        }
    }

    /// One X.224 frame from the server.
    pub fn admit(&mut self, frame: &[u8]) -> Admit {
        const FIRST: u32 = 0x1;
        const LAST: u32 = 0x2;
        let Ok(ctx) = ironrdp_pdu::mcs::decode_send_data_indication(frame) else {
            return Admit::Pass;
        };
        if ctx.channel_id != self.channel_id {
            return Admit::Pass;
        }
        let data = ctx.user_data;
        // A chunk too short for its header is IronRDP's to refuse.
        let (Some(length), Some(flags)) = (le_u32(data, 0), le_u32(data, 4)) else {
            return Admit::Pass;
        };
        let chunk = data.len() - 8;
        let (first, last) = (flags & FIRST != 0, flags & LAST != 0);
        if first {
            self.received = 0;
            self.open = false;
            self.dropping = false;
        }
        if self.dropping {
            self.dropping = !last;
            return Admit::Drop;
        }
        let declared = length as usize;
        // IronRDP takes a chunk of no message as a whole one, and holds nothing of it.
        if !first && !last && !self.open && chunk == declared && chunk <= self.max {
            return Admit::Pass;
        }
        self.open = !last;
        self.received += chunk;
        let verdict = if first && declared > self.max {
            self.dropping = !last;
            // CLIPRDR's own header follows: its message type is a format data response's.
            let data_response = data.get(8..10) == Some(&FAILED_DATA_RESPONSE[..2]);
            Admit::TooLarge { data_response }
        } else if self.received > self.max {
            Admit::Violation
        } else {
            Admit::Pass
        };
        if last {
            self.received = 0;
        }
        verdict
    }
}

fn le_u32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Feeds the processor a failed data response in place of one that was too large to read.
pub fn fail_data_response(cliprdr: &mut CliprdrClient) {
    if let Err(e) = cliprdr.process(&FAILED_DATA_RESPONSE) {
        tracing::debug!(error = %e, "the clipboard's refused data response");
    }
}
