// <salsa-terminal>, <salsa-desktop> and <salsa-player> in Preact's JSX,
// and the list elements the app draws with
// and the agent panel: their properties, and their events as `onsalsa-…`.

import type {
  ClipboardDetail,
  DesktopDetails,
  ErrorDetail,
  GapDetail,
  KeyboardLayoutSetting,
  LeaseDetail,
  NoticeDetail,
  PromptDetail,
  ReadyDetail,
  StatusDetail,
  WatchersDetail,
} from '@salsa/client';
import type {
  AgentEvent,
  AgentMessages,
  AgentMoment,
  AgentRun,
  AgentSource,
  AgentWatch,
  RecordingItem,
  RecordingListSource,
  RecordingsMessages,
  SalsaAgentElement,
  SalsaDesktopElement,
  SalsaPlayerElement,
  SalsaRecordingsElement,
  SalsaTargetsElement,
  SalsaTerminalElement,
  TargetItem,
  TransferDetail,
  TargetSource,
  TargetsMessages,
} from '@salsa/elements';
import type { HTMLAttributes, Ref } from 'preact';

interface SalsaEvents {
  'onsalsa-status'?: (event: CustomEvent<StatusDetail>) => void;
  'onsalsa-ready'?: (event: CustomEvent<ReadyDetail>) => void;
  'onsalsa-error'?: (event: CustomEvent<ErrorDetail>) => void;
  'onsalsa-escape'?: (event: CustomEvent<null>) => void;
  'onsalsa-clipboard'?: (event: CustomEvent<ClipboardDetail>) => void;
  'onsalsa-prompt'?: (event: CustomEvent<PromptDetail>) => void;
  'onsalsa-notice'?: (event: CustomEvent<NoticeDetail>) => void;
  'onsalsa-watchers'?: (event: CustomEvent<WatchersDetail>) => void;
  'onsalsa-lease'?: (event: CustomEvent<LeaseDetail>) => void;
}

/** What both elements take as properties. */
interface SalsaProps {
  escapeChord?: string;
}

declare module 'preact' {
  namespace JSX {
    interface IntrinsicElements {
      'salsa-terminal': HTMLAttributes<SalsaTerminalElement> &
        SalsaEvents &
        SalsaProps & {
          screenReader?: boolean;
          'onsalsa-gap'?: (event: CustomEvent<GapDetail>) => void;
          'onsalsa-transfer'?: (event: CustomEvent<TransferDetail>) => void;
          ref?: Ref<SalsaTerminalElement>;
        };
      'salsa-desktop': HTMLAttributes<SalsaDesktopElement> &
        SalsaEvents &
        SalsaProps & {
          protocol?: 'vnc' | 'rdp';
          keyboardLayout?: KeyboardLayoutSetting;
          cmdCtrl?: 'auto' | 'on' | 'off';
          muted?: boolean;
          zoom?: 'fit' | '100%';
          followAlong?: boolean;
          'onsalsa-details'?: (event: CustomEvent<DesktopDetails>) => void;
          ref?: Ref<SalsaDesktopElement>;
        };
      'salsa-player': HTMLAttributes<SalsaPlayerElement> & { zoom?: 'fit' | '100%'; ref?: Ref<SalsaPlayerElement> };
      'salsa-targets': HTMLAttributes<SalsaTargetsElement> & {
        q?: string;
        source?: TargetSource | null;
        link?: ((target: TargetItem) => string) | null;
        messages?: Partial<TargetsMessages>;
        'onsalsa-search'?: (event: CustomEvent<{ readonly q: string }>) => void;
        'onsalsa-open'?: (event: CustomEvent<{ readonly target: TargetItem }>) => void;
        'onsalsa-task'?: (event: CustomEvent<{ readonly target: TargetItem }>) => void;
        tasks?: boolean;
        ref?: Ref<SalsaTargetsElement>;
      };
      'salsa-agent': HTMLAttributes<SalsaAgentElement> & {
        target?: string;
        source?: AgentSource | null;
        link?: ((watch: AgentWatch) => string) | null;
        takeOver?: ((watch: AgentWatch) => void) | null;
        moment?: ((event: AgentEvent) => AgentMoment | null) | null;
        run?: string;
        messages?: Partial<AgentMessages>;
        'onsalsa-run'?: (event: CustomEvent<{ readonly run: AgentRun | null }>) => void;
        'onsalsa-events'?: (event: CustomEvent<{ readonly run: AgentRun; readonly events: readonly AgentEvent[] }>) => void;
        ref?: Ref<SalsaAgentElement>;
      };
      'salsa-recordings': HTMLAttributes<SalsaRecordingsElement> & {
        source?: RecordingListSource | null;
        link?: ((recording: RecordingItem) => string) | null;
        whoLink?: ((recording: RecordingItem) => string) | null;
        messages?: Partial<RecordingsMessages>;
        'onsalsa-open'?: (event: CustomEvent<{ readonly recording: RecordingItem }>) => void;
        ref?: Ref<SalsaRecordingsElement>;
      };
    }
  }
}
