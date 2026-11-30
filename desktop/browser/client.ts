import type { AppState, BrowserSession, Command, DesktopAPI, ImageEvent } from '../shared/protocol';

interface SnapshotResponse {
  stateRevision?: number;
  state?: AppState | null;
  session?: BrowserSession;
}
interface PollResponse extends SnapshotResponse {
  revision: number;
  state: AppState | null;
  images: ImageEvent[];
  error: string | null;
  session?: BrowserSession;
}
type CommandResponse = SnapshotResponse;
type NativeActionResponse = SnapshotResponse & { applied?: boolean };
type VersionedSession = BrowserSession & { stateRevision?: number };
interface PendingRepeat {
  key: string;
  selection: number | null;
  projectGeneration: number;
  result: Promise<CommandResponse>;
}
interface PendingTapeSeek {
  projectGeneration: number;
  revision: string;
  result: Promise<CommandResponse>;
}
interface ClientOptions {
  token: string;
  fetch: typeof fetch;
  pollInterval?: number;
  companion?: boolean;
}

/** The browser has no filesystem/process API. Every mutation goes to the
 * authenticated host, then to Rust's validated controller commands. LAN guests
 * use a separate restricted listener and never decode or generate media locally. */
export function createBrowserClient(options: ClientOptions): DesktopAPI & { dispose(): void } {
  let state: AppState | null = null;
  let error: string | null = null;
  let revision = 0;
  let stateRevision: number | null = null;
  let stopped = false;
  let session: BrowserSession | null = null;
  const sessions = new Set<(session: BrowserSession) => void>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const states = new Set<(state: AppState) => void>();
  const images = new Set<(image: ImageEvent) => void>();
  const errors = new Set<(message: string) => void>();
  const cachedImages = new Map<string, ImageEvent>();

  function report(message: string) {
    if (error === message) return;
    error = message;
    errors.forEach((listener) => listener(message));
  }

  async function request<T>(path: string, body?: unknown): Promise<T> {
    const response = await options.fetch(path, {
      method: body === undefined ? 'GET' : 'POST',
      headers: {
        Authorization: `Bearer ${options.token}`,
        ...(options.companion ? { "X-Folder-Companion": "map" } : {}),
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: 'no-store',
      credentials: 'omit',
      signal: path === '/api/action' ? undefined : AbortSignal.timeout(35_000),
    });
    const result = await response.json() as T & { error?: string };
    if (!response.ok) throw new Error(result.error ?? `本地服务请求失败 (${response.status})`);
    return result;
  }

  function acceptSession(next: BrowserSession | undefined) {
    if (!next || (session && next.commandRevision < session.commandRevision)) return;
    const changed = JSON.stringify(next) !== JSON.stringify(session);
    session = next;
    if (changed) sessions.forEach((listener) => listener(next));
  }

  function acceptState(next: AppState) {
    const changedProject = state?.projectGeneration !== next.projectGeneration;
    if (changedProject) {
      for (const [key, image] of cachedImages) {
        if (image.projectGeneration !== next.projectGeneration) cachedImages.delete(key);
      }
    }
    state = next;
    states.forEach((listener) => listener(next));
    if (changedProject) cachedImages.forEach((image) => {
      if (image.projectGeneration === next.projectGeneration) images.forEach((listener) => listener(image));
    });
  }

  function acceptSnapshot(next: SnapshotResponse) {
    if (next.session && session && next.session.commandRevision < session.commandRevision) return false;
    const version = Number.isSafeInteger(next.stateRevision) && next.stateRevision! >= 0
      ? next.stateRevision! : null;
    // Legacy unversioned responses are usable only until the host establishes
    // snapshot ordering. Commands and autonomous worker updates have separate
    // clocks: an equal command revision does not imply an equally new snapshot.
    if (stateRevision !== null && (version === null || version < stateRevision)) return false;
    if (version !== null) stateRevision = version;
    acceptSession(next.session);
    if (next.state) acceptState(next.state);
    return true;
  }

  function acceptVersionedSession(next: VersionedSession): BrowserSession {
    const { stateRevision: version, ...plain } = next;
    if (!acceptSnapshot({ stateRevision: version, session: plain }) && !session) {
      throw new Error('项目或素材列表已更新，请等待界面刷新后重试');
    }
    return session ?? plain;
  }

  async function poll() {
    if (stopped) return;
    try {
      const batch = await request<PollResponse>(`/api/poll?after=${revision}`);
      if (stopped) return;
      acceptSnapshot(batch);
      // Snapshot ordering must not consume the event cursor or discard images
      // that only polling can deliver, including in a stale-state response.
      for (const image of batch.images) {
        // Keep future-project frames until their state arrives, but never let
        // an obsolete project's frame replace a current cached image.
        if (state && image.projectGeneration < state.projectGeneration) continue;
        const key = image.target === 'preview' ? 'preview' : `thumbnail:${image.index}`;
        cachedImages.delete(key);
        cachedImages.set(key, image);
        while (cachedImages.size > 256) cachedImages.delete(cachedImages.keys().next().value!);
        if (image.projectGeneration === state?.projectGeneration) images.forEach((listener) => listener(image));
      }
      revision = Math.max(revision, batch.revision);
      if (batch.error) report(batch.error);
    } catch (cause) {
      if (!stopped) report(cause instanceof Error ? cause.message : '无法连接本地 Rust 服务');
    } finally {
      if (!stopped) timer = setTimeout(poll, options.pollInterval ?? 40);
    }
  }

  async function nativeAction(name: string, useProject = false): Promise<NativeActionResponse> {
    if (session?.role === 'guest') throw new Error('此操作只能由主机执行');
    pendingTapeSeek = null;
    pendingRepeat = null;
    const projectGeneration = state?.projectGeneration ?? 0;
    const expectedSelection = state?.selected ?? null;
    const commandRevision = session?.commandRevision ?? 0;
    const locale = typeof document === 'undefined' ? undefined : document.documentElement.lang;
    await queue;
    const result = await request<NativeActionResponse>('/api/action', { name, useProject, projectGeneration, expectedSelection, commandRevision, locale });
    acceptSnapshot(result);
    return result;
  }

  async function action(name: string, useProject = false): Promise<void> {
    await nativeAction(name, useProject);
  }

  // Serialize commands so quick selection/mark/seek actions preserve user order.
  let queue: Promise<void> = Promise.resolve();
  let pendingTapeSeek: PendingTapeSeek | null = null;
  let pendingRepeat: PendingRepeat | null = null;
  const api: DesktopAPI & { dispose(): void } = {
    command(command: Command) {
      const hostAudio = command.type === 'toggle_preview_mute' || command.type === 'preview_volume';
      if (hostAudio && session?.role === 'guest') return Promise.reject(new Error('此操作只能由主机执行'));
      if (command.type === 'preview_volume' && (!Number.isInteger(command.volume) || command.volume < 0 || command.volume > 100)) {
        return Promise.reject(new Error('预览音量必须是 0 到 100 的整数'));
      }
      if (command.type === 'idle_delay') {
        if (session?.role === 'guest') return Promise.reject(new Error('此操作只能由主机执行'));
        if (!Number.isInteger(command.seconds) || command.seconds < 5 || command.seconds > 3600) return Promise.reject(new Error('后台准备延迟必须为 5 到 3600 秒的整数'));
      }
      if (command.type === 'playback_mode') {
        if (session?.role === 'guest') return Promise.reject(new Error('此操作只能由主机执行'));
        if (command.mode !== 'clip' && command.mode !== 'source_tape') return Promise.reject(new Error('播放模式无效'));
      }
      if (command.type === 'source_tape_seek' && (
        !Number.isFinite(command.seconds) || command.seconds < 0 || typeof command.revision !== 'string' || !/^[0-9a-f]{64}$/.test(command.revision)
      )) return Promise.reject(new Error('素材串定位参数无效，请等待界面刷新后重试'));
      // Guest dialogs and viewport size are browser-local. They must not pause
      // the host, clear its modal guard, or trigger a different proxy resolution.
      if (session?.role === 'guest' && (command.type === 'dialog' || command.type === 'preview_width')) return Promise.resolve();
      const projectGeneration = state?.projectGeneration ?? 0;
      const expectedSelection = state?.selected ?? null;
      const commandRevision = session?.commandRevision ?? 0;
      const navigation = command.type === 'step' || command.type === 'navigate';
      const tagToggle = (command.type === 'apply_tag' || command.type === 'apply_tags') && command.toggle === true;
      const repeatKey = navigation || command.type === 'pause_preview' ? command.type : tagToggle ? JSON.stringify(command) : null;
      // Entering Map pauses playback. A second entry or an immediately invoked map action
      // belongs after that local pause and must still reject any intervening collaborator edit.
      const followsMapPause = pendingRepeat?.key === 'pause_preview' && (command.type === 'pause_preview'
        || (command.type === 'select' && command.previewPaused) || command.type === 'map_reclassify'
        || (command.type === 'apply_tag' && !command.toggle) || command.type === 'clear_tag');
      const fixedSelection = tagToggle || followsMapPause;
      const repeatPredecessor = pendingRepeat && (pendingRepeat.key === repeatKey || followsMapPause)
        && (!fixedSelection || pendingRepeat.selection === expectedSelection)
        && pendingRepeat.projectGeneration === projectGeneration ? pendingRepeat : null;
      // View updates and host audio leave the selected media and shared revision intact.
      const preservesSelection = hostAudio || command.type === 'thumbnails' || command.type === 'preview_width';
      if (!preservesSelection) pendingRepeat = null;
      // Playback, frame-step, navigation, and subsequent tape seeks may be
      // queued before a seek's new selection arrives. Use its exact response;
      // metadata edits retain their original scope, and newer polls must never
      // supply a dependent command's scope.
      const predecessor = (command.type === 'toggle_playback' || navigation || command.type === 'source_tape_seek')
        && pendingTapeSeek?.projectGeneration === projectGeneration
        && pendingTapeSeek.revision === state?.sourceTape?.revision
        && (command.type !== 'source_tape_seek' || command.revision === pendingTapeSeek.revision)
        ? pendingTapeSeek : null;
      if (!preservesSelection) pendingTapeSeek = null;
      const run = async (): Promise<CommandResponse> => {
        let selection = expectedSelection;
        let revision = commandRevision;
        if (predecessor) {
          const previous = await predecessor.result;
          if (!previous.state || !previous.session
            || previous.state.projectGeneration !== projectGeneration
            || previous.state.sourceTape?.revision !== predecessor.revision) {
            throw new Error('源磁带已更新，请等待界面刷新后重试');
          }
          selection = previous.state.selected;
          revision = previous.session.commandRevision;
        }
        if (repeatPredecessor) {
          // Use only this local predecessor, never a newer collaborator poll.
          const previous = await repeatPredecessor.result;
          if (!previous.state || !previous.session || previous.state.projectGeneration !== projectGeneration
            || (fixedSelection && previous.state.selected !== expectedSelection)) {
            throw new Error('项目或素材列表已更新，请等待界面刷新后重试');
          }
          selection = previous.state.selected;
          revision = previous.session.commandRevision;
        }
        const result = await request<CommandResponse>('/api/command', { command, projectGeneration, expectedSelection: selection, commandRevision: revision });
        acceptSnapshot(result);
        return result;
      };
      const response = queue.then(run);
      if (repeatKey) {
        const pending = { key: repeatKey, selection: expectedSelection, projectGeneration, result: response };
        pendingRepeat = pending;
        const clear = () => { if (pendingRepeat === pending) pendingRepeat = null; };
        void response.then(clear, clear);
      }
      if (command.type === 'source_tape_seek') {
        const pending = { projectGeneration, revision: command.revision, result: response };
        pendingTapeSeek = pending;
        const clear = () => { if (pendingTapeSeek === pending) pendingTapeSeek = null; };
        void response.then(clear, clear);
      }
      const result = response.then(() => {});
      queue = result.catch(() => {});
      return result;
    },
    async getSession() {
      const next = await request<VersionedSession>('/api/session');
      return acceptVersionedSession(next);
    },
    async setSharing(enabled, address) {
      pendingTapeSeek = null;
      pendingRepeat = null;
      if (session?.role === 'guest') throw new Error('共享只能由主机控制');
      await queue;
      const next = await request<VersionedSession>('/api/sharing', { enabled, address });
      return acceptVersionedSession(next);
    },
    onSession(callback) {
      sessions.add(callback);
      if (session) callback(session);
      return () => { sessions.delete(callback); };
    },
    chooseProject: () => action('chooseProject'),
    chooseMediaTools: () => action('chooseMediaTools'),
    chooseProxyLocation: (useProject) => action('chooseProxyLocation', useProject),
    importDatabase: () => action('importDatabase'),
    exportDatabase: () => action('exportDatabase'),
    importPreset: async () => (await nativeAction('importPreset')).applied === true,
    exportPreset: () => action('exportPreset'),
    exportRange: () => action('exportRange'),
    async shutdown() {
      await action('shutdown');
      api.dispose();
    },
    async searchVideoMap(filters, projectGeneration, mapRevision) {
      const result = await request<{ indices: number[] }>('/api/map/search', { filters, projectGeneration, mapRevision });
      return result.indices;
    },
    async getState() {
      if (state) return state;
      const requestedAtRevision = revision;
      const result = await request<SnapshotResponse>('/api/state');
      if (result.stateRevision !== undefined || revision === requestedAtRevision) acceptSnapshot(result);
      return state;
    },
    onState(callback) {
      states.add(callback);
      if (state) callback(state);
      return () => { states.delete(callback); };
    },
    onImage(callback) {
      images.add(callback);
      cachedImages.forEach((image) => {
        if (image.projectGeneration === state?.projectGeneration) callback(image);
      });
      return () => { images.delete(callback); };
    },
    onError(callback) {
      errors.add(callback);
      if (error) callback(error);
      return () => { errors.delete(callback); };
    },
    dispose() {
      stopped = true;
      clearTimeout(timer);
      states.clear(); images.clear(); errors.clear(); sessions.clear(); cachedImages.clear();
    },
  };
  void poll();
  return api;
}

if (typeof window !== 'undefined') {
  const fromFragment = new URLSearchParams(location.hash.slice(1)).get('token');
  if (fromFragment) {
    sessionStorage.setItem('folder-dit-session', fromFragment);
    history.replaceState(null, '', location.pathname + location.search);
  }
  const token = fromFragment ?? sessionStorage.getItem('folder-dit-session') ?? '';
  const companion = new URLSearchParams(location.search).get("view") === "map";
  window.folder = createBrowserClient({ token, fetch: window.fetch.bind(window), companion });
  window.addEventListener('pagehide', () => {
    if (!companion) navigator.sendBeacon('/api/disconnect', JSON.stringify({ token }));
  });
}
