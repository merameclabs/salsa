// @salsa/client's public entry: what an embedder imports. Its
// declarations, and every module they reach, are the package's API report (api/client.api.d.ts).

export { type DialAhead, type PublicJwk, type Ticket, TicketError, type TicketRequest, type TicketSource } from './net/tickets.ts';
export type { ClipboardFormats } from './clipboard.ts';
export {
  type ClipboardDetail,
  type DesktopSize,
  type ErrorDetail,
  type LeaseDetail,
  type LeaseRequestKind,
  type NoticeDetail,
  type PromptDetail,
  type ReadyDetail,
  SalsaSession,
  type SessionEventMap,
  type SessionOptions,
  type SessionStatus,
  type StatusDetail,
  type TerminalSize,
  type Transport,
} from './session.ts';
export { DEFAULT_ESCAPE_CHORD, type EscapeChord, parseEscapeChord } from './escape.ts';
// A text field's microphone, whose words Salsa's speech_transcribe gives.
export { type ListenOptions, MAX_CLIP_MS, type Microphone, type MicrophoneOptions, type MicrophoneWords, listen, microphone } from './speech.ts';
// A session's workers and WebAssembly, made ahead.
export { type PrepareOptions, prepareSessions } from './workers.ts';
// A script URL the page's `salsa` Trusted Types policy vouches for, exactly: the app's
// service worker's, which `navigator.serviceWorker.register` takes under the CSP.
export { exactScriptUrl } from './trusted-types.ts';
export type { WatchersDetail, WatchersParticipant } from './watchers.ts';
export { type GapDetail, type TerminalEventMap, type TerminalGap, TerminalSession, type TerminalSessionOptions } from './terminal-session.ts';
export type { TerminalTheme } from './terminal-theme.ts';
export {
  type DesktopDetails,
  type DesktopEgress,
  type DesktopEventMap,
  type DesktopFullscreenOptions,
  DesktopSession,
  type DesktopSessionOptions,
  type DesktopZoom,
  type KeyboardLayoutSetting,
} from './desktop-session.ts';
export type { KeyboardLayoutId } from './swp/index.ts';
export {
  type CheckpointPicture,
  type NoCheckpoint,
  type Rgba,
  type PlayerEventMap,
  type PlayerOptions,
  type PlayerSpeed,
  type PlayerState,
  type PlayerStateDetail,
  type PlayerTimeDetail,
  type PlayerTimelineDetail,
  RecordingPlayer,
  type RecordingKind,
  type RecordingRequest,
  type RecordingSource,
  type TimelineEntry,
} from './player/recording-player.ts';
export { type PlaybackGrant, type PlaybackGrantSource, playbackSource } from './player/playback-source.ts';
// embed-terminal-files: what a terminal's file transfers ask their host for, and a source that moves
// each file with Salsa itself, with a file grant.
export {
  type FileDownloadRequest,
  type FileGrant,
  type FileGrantSource,
  type FileSource,
  type FileUploadRequest,
  type FileUploaded,
  fileGrantAccess,
  fileGrantSource,
} from './files.ts';
// A session's files of any size, by every way its target has: uploads in parts that go on after a
// break, downloads the browser saves itself, the target's folders.
export {
  bestWay,
  type DownloadOptions,
  droppedFiles,
  ended,
  type FileMove,
  FileMoves,
  type FileMovesEventMap,
  type FileMoveState,
  type FilesAccess,
  type FilesCopied,
  type FilesNotice,
  type FilesOffer,
  type FileWay,
  type FileWayOffer,
  type FolderEntry,
  type FolderListing,
  type IfExists,
  type Picked,
  pickedFiles,
  type PickedFile,
  type SessionLink,
  type UploadOptions,
} from './file-transfers.ts';
// How an agent's words are shown to the person who decides on them: `<salsa-agent>` and Salsa's app do.
export { shown } from './shown.ts';
