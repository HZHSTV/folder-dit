/** Wire contract shared by the local browser bridge and the React view.
 * Rust validates every command again; only native dialogs supply filesystem destinations.
 */
export type TagTree = 'category' | 'shot' | `dimension:${number}`;
export type AppearanceMode = 'auto' | 'light' | 'dark';
export type Language = 'auto' | 'zh-CN' | 'en';
export type AccelerationMode = 'software' | 'hardware';
export type PlaybackMode = 'clip' | 'source_tape';
export type FilterExpression =
  | { op: 'filter'; filters: FilterCriteria }
  | { op: 'not'; expr: FilterExpression }
  | { op: 'and' | 'or'; children: FilterExpression[] };
export interface AdvancedFilters {
  mediaType: 'all' | 'video' | 'image';
  durationMin: number | null;
  durationMax: number | null;
  durationMinExclusive: boolean;
  durationMaxExclusive: boolean;
  resolution: 'all' | 'sd' | 'hd' | 'full_hd' | 'uhd';
  frameRateMin: number | null;
  frameRateMax: number | null;
  frameRateMinExclusive: boolean;
  frameRateMaxExclusive: boolean;
  videoCodec: string;
  audio: 'all' | 'with' | 'without';
  classification: 'all' | 'marked' | 'unmarked';
}
export interface FilterCriteria {
  query: string;
  tagQuery: string;
  dateFrom: string;
  dateTo: string;
  advanced: AdvancedFilters;
}
export interface MediaFilters extends FilterCriteria {
  expression?: FilterExpression;
}
export interface SourceTapeSegment {
  index: number;
  start: number;
  duration: number;
}
export interface SourceTapeState {
  segments: SourceTapeSegment[];
  duration: number;
  seconds: number | null;
  excludedCount: number;
  /** Identifies this exact ordered set of sources and durations. */
  revision: string;
}
export interface TagDimension { id: TagTree; name: string; order: number }
export interface TagRule {
  id: number;
  tree: TagTree;
  parent: number | null;
  name: string;
  shortcut: string | null;
  order: number;
  ignoreShortMedia: boolean | null;
}
export interface MediaItem {
  index: number;
  path: string;
  pathComponents: string[];
  name: string;
  displayLabel: string | null;
  mediaType: 'video' | 'image' | 'audio' | 'unknown';
  bytes: number;
  width: number | null;
  height: number | null;
  frameRate: number | null;
  videoCodec: string | null;
  audioCodec: string | null;
  hasAudio: boolean | null;
  status: string;
  duration: number | null;
  durationState: 'loading' | 'ready' | 'unavailable';
  captureTime: string | null;
  automaticDate: string | null;
  manualDate: string | null;
  mediaId: number | null;
  assignments: Partial<Record<TagTree, number[]>>;
  category: number[];
  shot: number[];
  error: string | null;
}
export interface OrganizeMove {
  source: string;
  destination: string;
  error: string | null;
}
export interface AppState {
  /** Host-only. Guests never need to set up the application or install video tools. */
  onboardingComplete?: boolean;
  mediaTools: {
    checking: boolean;
    error: string | null;
    platform: string;
    windowsBuild?: number | null;
    packageManager?: 'brew' | 'port' | 'winget' | null;
    installCommand?: string | null;
    installStatus?: 'idle' | 'installing' | 'retrying' | 'failed' | 'support' | 'configuration';
    installLog?: string | null;
  };
  previewAudio: { muted: boolean; volume: number };
  appearance: { mode: AppearanceMode; language: Language; fullscreen: boolean; error: string | null };
  rulesRevision: string;
  /** Controller media/metadata revision; stable during playback. */
  mapRevision: string;
  dimensions: TagDimension[];
  /** Host: absolute project root. Guest: display name only, never a filesystem destination. */
  projectRoot: string | null;
  projectGeneration: number;
  items: MediaItem[];
  visibleIndices: number[];
  selected: number | null;
  message: string;
  scanning: boolean;
  organizePlan: OrganizeMove[] | null;
  exporting: boolean;
  organizing: boolean;
  organizationReport: string | null;
  tagError: string | null;
  configError: string | null;
  proxyLocationNeeded: boolean;
  proxyStatus: string | null;
  preferences: { autoplay: boolean; playbackSpeed: number; playbackMode: PlaybackMode; fileView: 'tree' | 'list'; copyVerifyHash: boolean; idleRender: boolean; idleSeconds: number; hardwareDecode: boolean; hardwareDecodeAvailable: boolean; video: { decode: AccelerationMode; encode: AccelerationMode } };
  filters: MediaFilters;
  filterRevision: string;
  preview: {
    seconds: number;
    duration: number | null;
    playing: boolean;
    error: string | null;
    splitIn: number | null;
    splitOut: number | null;
    canExport: boolean;
    bufferedRanges: [number, number][];
  };
  sourceTape: SourceTapeState;
  rules: TagRule[];
}
export type Command =
  | { type: 'check_media_tools' }
  | { type: 'install_media_tools'; retry: boolean }
  | { type: 'finish_onboarding' }
  | { type: 'appearance'; mode: AppearanceMode }
  | { type: 'language'; language: Language }
  | { type: 'fullscreen_default'; enabled: boolean }
  | { type: 'toggle_preview_mute' }
  | { type: 'preview_volume'; volume: number }
  | { type: 'merge_duplicate_rules'; expectedRevision: string }
  | { type: 'refresh' }
  | { type: 'prepare_organization' }
  | { type: 'execute_organization' }
  | { type: 'cancel_organization' }
  | { type: 'close_organization' }
  | { type: 'copy_verification'; enabled: boolean }
  | { type: 'pause_preview' }
  | { type: 'select'; index: number; previewPaused?: boolean }
  | { type: 'navigate'; forward: boolean }
  | { type: 'filters'; query: string; tagQuery: string; expression?: FilterExpression; dateFrom: string; dateTo: string; advanced?: AdvancedFilters; expectedRevision: string }
  | { type: 'autoplay'; enabled: boolean }
  | { type: 'playback_speed'; speed: number }
  | { type: 'playback_mode'; mode: PlaybackMode }
  | { type: 'file_view'; value: 'tree' | 'list' }
  | { type: 'idle_render'; enabled: boolean }
  | { type: 'idle_delay'; seconds: number }
  | { type: 'hardware_decode'; enabled: boolean }
  | { type: 'video_acceleration'; decode: AccelerationMode; encode: AccelerationMode }
  | { type: 'preview_width'; width: number }
  | { type: 'toggle_playback' }
  | { type: 'seek'; seconds: number }
  | { type: 'source_tape_seek'; seconds: number; revision: string }
  | { type: 'step'; forward: boolean }
  | { type: 'mark'; markIn: boolean }
  | { type: 'clear_mark'; markIn: boolean }
  | { type: 'clear_range' }
  | { type: 'cancel_export' }
  | { type: 'generate_label' }
  | { type: 'generate_all_labels' }
  | { type: 'clear_label' }
  | { type: 'trash' }
  | { type: 'apply_tag'; id: number; toggle?: boolean }
  | { type: 'apply_tags'; ids: number[]; toggle?: boolean }
  | { type: 'clear_tag'; tree: TagTree }
  | { type: 'map_reclassify'; index: number; mediaId: number | null; projectGeneration: number; expectedRevision: string; assignments: [TagTree, number | null][] }
  | { type: 'manual_date'; value: string }
  | { type: 'save_dimension'; id: TagTree | null; name: string; order: number; expectedRevision: string }
  | { type: 'save_rule'; rule: TagRule; expectedRevision: string }
  | { type: 'delete_rule'; id: number; expectedRevision: string }
  | { type: 'shortcut'; key: string; tree?: TagTree }
  | { type: 'thumbnails'; indices: number[] }
  | { type: 'dialog'; open: boolean }
  | { type: 'open_proxy_dialog' }
  | { type: 'close_proxy_dialog' };
export type BackendCommand = Command
  | { type: 'search_video_map'; projectGeneration: number; mapRevision: string; criteria: FilterCriteria; expression?: FilterExpression | null }
  | { type: 'media_tools_location'; path: string }
  | { type: 'open_project'; path: string }
  | { type: 'proxy_location'; path: string }
  | { type: 'import_database'; path: string }
  | { type: 'export_database'; path: string }
  | { type: 'import_preset'; path: string }
  | { type: 'export_preset'; path: string }
  | { type: 'export_range'; path: string }
  | { type: 'snapshot' }
  | { type: 'shutdown' };
export interface ImageEvent {
  event: 'image';
  target: 'preview' | 'thumbnail';
  projectGeneration: number;
  index: number;
  dataUrl: string | null;
}
export type BackendEvent =
  | { event: 'state'; state: AppState }
  | ImageEvent
  | { id: number; ok: boolean; error?: string; indices?: number[] };
export interface BrowserSession {
  role: 'host' | 'guest';
  sharing: boolean;
  addresses: string[];
  inviteUrl: string | null;
  commandRevision: number;
}
export interface DesktopAPI {
  searchVideoMap(filters: MediaFilters, projectGeneration: number, mapRevision: string): Promise<number[]>;
  getSession(): Promise<BrowserSession>;
  setSharing(enabled: boolean, address?: string): Promise<BrowserSession>;
  onSession(callback: (session: BrowserSession) => void): () => void;
  chooseMediaTools(): Promise<void>;
  command(command: Command): Promise<void>;
  chooseProject(): Promise<void>;
  chooseProxyLocation(useProject: boolean): Promise<void>;
  importDatabase(): Promise<void>;
  exportDatabase(): Promise<void>;
  /** True only when the native picker selected a file and the import succeeded. */
  importPreset(): Promise<boolean>;
  exportPreset(): Promise<void>;
  exportRange(): Promise<void>;
  shutdown(): Promise<void>;
  getState(): Promise<AppState | null>;
  onState(callback: (state: AppState) => void): () => void;
  onImage(callback: (image: ImageEvent) => void): () => void;
  onError(callback: (message: string) => void): () => void;
}
declare global {
  interface Window { folder: DesktopAPI }
}
