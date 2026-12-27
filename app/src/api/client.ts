import { tx } from "../i18n";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  GlassRegion,
  GlassTint,
  WindowChrome,
  AnswerDecisionData,
  AnswerDecisionRequest,
  ApiEnvelope,
  ApiErrorPayload,
  ApproveCheckData,
  ApproveCheckRequest,
  ChangedEvent,
  CheckUpdatesData,
  ConfigureVaultData,
  ConfigureVaultRequest,
  EmptyRequest,
  EventMap,
  EventResultData,
  GetProjectData,
  GetProjectRequest,
  GetSetupLocationsData,
  LocalConfig,
  GetSnapshotRequest,
  HealthEvent,
  InstallLocalData,
  InstallLocalRequest,
  LinkRepoData,
  ListThemePacksData,
  ListStandalonePluginsData,
  RemoveStandalonePluginRequest,
  SetPluginAttachmentRequest,
  ThemePack,
  MailEditData,
  MailEditRequest,
  MailPostData,
  PointRequest,
  MailPostRequest,
  MailReactRequest,
  MailMarkReadData,
  MailMarkReadRequest,
  MailArchiveData,
  MailArchiveRequest,
  MailDeleteData,
  MailDeleteRequest,
  MailSetStatusData,
  MailSetStatusRequest,
  MailSetTagsData,
  MailSetTagsRequest,
  MailMergeTagsData,
  MailMergeTagsRequest,
  MailHandoffActionData,
  MailHandoffActionRequest,
  UnlinkRepoData,
  TestNoticeData,
  OpenReportData,
  OpenReportRequest,
  GetBindingsData,
  SetBindingRequest,
  SetBindingData,
  SkillData,
  SkillRequest,
  BindAllData,
  BindAllRequest,
  UnlinkRepoRequest,
  LinkRepoRequest,
  NotificationFocus,
  OpenPreviewData,
  OpenReleaseData,
  OpenPreviewRequest,
  OpenUrlData,
  OpenUrlRequest,
  PrepareAnswerData,
  PrepareAnswerRequest,
  ReadReportData,
  ReadReportRequest,
  ReportAnnotationsRequest,
  ReportAnnotationsView,
  ResolveRescueData,
  ResolveRescueRequest,
  ReviewDeliveryData,
  ReviewDeliveryRequest,
  RunCheckData,
  RunCheckRequest,
  SearchData,
  SearchRequest,
  SetPolicyRequest,
  SetPreferencesData,
  SetPreferencesRequest,
  SnoozeNeedData,
  SnoozeNeedRequest,
  DismissNeedRequest,
  CloseStepsRequest,
  DropStepsData,
  DropStepsRequest,
  ReopenStepsRequest,
  TrackWindowRequest,
  SetRuleRequest,
  Snapshot,
  StorageUsage,
  UnblockEvent,
  UpdateFeatureRequest,
  UpdateEvent,
  UploadEvent,
  NavigateEvent,
  UpdateProjectRequest,
  RequestWakeData,
  RequestWakeRequest,
  SetWakeConfigRequest,
  WakeConfigResponse,
} from "./types";

export type Surface = "main" | "popover";

export class ApiError extends Error {
  readonly code: string;
  readonly field: string | undefined;
  readonly details: { field: string; message: string }[] | undefined;
  readonly hint: string;
  readonly retryable: boolean;

  constructor(payload: ApiErrorPayload) {
    super(payload.message);
    this.name = "ApiError";
    this.code = payload.code;
    this.field = payload.field;
    this.details = payload.details;
    this.hint = payload.hint;
    this.retryable = payload.retryable;
  }
}

export function isApiError(error: unknown): error is ApiError {
  return error instanceof ApiError;
}

export function errorCode(error: unknown): string {
  return isApiError(error) ? error.code : "E_IO";
}

export interface Transport {
  invoke(command: string, request: unknown): Promise<unknown>;
  listen<K extends keyof EventMap>(
    event: K,
    handler: (payload: EventMap[K]) => void,
  ): Promise<UnlistenFn>;
}

export interface AgendarClient {
  readonly mode: "tauri" | "fixture";
  getSnapshot(): Promise<Snapshot>;
  getSetupLocations(): Promise<GetSetupLocationsData>;
  getLocalConfig(): Promise<LocalConfig>;
  getStorageUsage(): Promise<StorageUsage>;
  getProject(request: GetProjectRequest): Promise<GetProjectData>;
  search(request: SearchRequest): Promise<SearchData>;
  prepareAnswer(request: PrepareAnswerRequest): Promise<PrepareAnswerData>;
  answerDecision(request: AnswerDecisionRequest): Promise<AnswerDecisionData>;
  reviewDelivery(request: ReviewDeliveryRequest): Promise<ReviewDeliveryData>;
  resolveRescue(request: ResolveRescueRequest): Promise<ResolveRescueData>;
  updateProject(request: UpdateProjectRequest): Promise<EventResultData>;
  updateFeature(request: UpdateFeatureRequest): Promise<EventResultData>;
  dropSteps(request: DropStepsRequest): Promise<DropStepsData>;
  closeSteps(request: CloseStepsRequest): Promise<DropStepsData>;
  reopenSteps(request: ReopenStepsRequest): Promise<DropStepsData>;
  trackWindow(request: TrackWindowRequest): Promise<EventResultData>;
  setPolicy(request: SetPolicyRequest): Promise<EventResultData>;
  setRule(request: SetRuleRequest): Promise<EventResultData>;
  readReport(request: ReadReportRequest): Promise<ReadReportData>;
  reportAnnotations(project: string, docSha256: string): Promise<ReportAnnotationsView>;
  approveCheck(request: ApproveCheckRequest): Promise<ApproveCheckData>;
  runCheck(request: RunCheckRequest): Promise<RunCheckData>;
  setPreferences(request: SetPreferencesRequest): Promise<SetPreferencesData>;
  snoozeNeed(request: SnoozeNeedRequest): Promise<SnoozeNeedData>;
  dismissNeed(request: DismissNeedRequest): Promise<SetPreferencesData>;
  configureVault(request: ConfigureVaultRequest): Promise<ConfigureVaultData>;
  installLocal(request: InstallLocalRequest): Promise<InstallLocalData>;
  linkRepo(request: LinkRepoRequest): Promise<LinkRepoData>;
  unlinkRepo(request: UnlinkRepoRequest): Promise<UnlinkRepoData>;
  testNotice(): Promise<TestNoticeData>;
  openReport(request: OpenReportRequest): Promise<OpenReportData>;
  getBindings(): Promise<GetBindingsData>;
  setBinding(request: SetBindingRequest): Promise<SetBindingData>;
  skill(request: SkillRequest): Promise<SkillData>;
  bindAll(): Promise<BindAllData>;
  showMain(target?: { project: string; item_id: string } | { view: "about" } | { view: "inbox" }): Promise<void>;
  hidePopover(): Promise<void>;
  windowChrome(): Promise<WindowChrome>;
  setGlassRegions(regions: GlassRegion[], tint: GlassTint | null): Promise<void>;
  openPreview(request: OpenPreviewRequest): Promise<OpenPreviewData>;
  checkUpdates(): Promise<CheckUpdatesData>;
  openRelease(): Promise<OpenReleaseData>;
  mailFile(request: ReadReportRequest & { message_id: string; action: "open" | "reveal"; name?: string }): Promise<void>;
  openUrl(request: OpenUrlRequest): Promise<OpenUrlData>;
  adjustResource?(request: import("./resources").ResourceRequest): Promise<{ event_id: string }>;
  requestPoint(request: PointRequest): Promise<{ event_id: string }>;
  mailPost(request: MailPostRequest): Promise<MailPostData>;
  mailEdit(request: MailEditRequest): Promise<MailEditData>;
  mailReact(request: MailReactRequest): Promise<EventResultData>;
  mailSetStatus(request: MailSetStatusRequest): Promise<MailSetStatusData>;
  mailArchive(request: MailArchiveRequest): Promise<MailArchiveData>;
  mailDelete(request: MailDeleteRequest): Promise<MailDeleteData>;
  mailMarkRead(request: MailMarkReadRequest): Promise<MailMarkReadData>;
  mailSetTags(request: MailSetTagsRequest): Promise<MailSetTagsData>;
  mailMergeTags(request: MailMergeTagsRequest): Promise<MailMergeTagsData>;
  mailHandoffAction(request: MailHandoffActionRequest): Promise<MailHandoffActionData>;
  requestWake(request: RequestWakeRequest): Promise<RequestWakeData>;
  getWakeConfig(): Promise<WakeConfigResponse>;
  setWakeConfig(request: SetWakeConfigRequest): Promise<WakeConfigResponse>;
  listThemePacks(): Promise<ThemePack[]>;
  listStandalonePlugins(): Promise<ListStandalonePluginsData>;
  setPluginAttachment(request: SetPluginAttachmentRequest): Promise<ListStandalonePluginsData>;
  removeStandalonePlugin(request: RemoveStandalonePluginRequest): Promise<ListStandalonePluginsData>;
  onChanged(handler: (event: ChangedEvent) => void): Promise<UnlistenFn>;
  onHealth(handler: (event: HealthEvent) => void): Promise<UnlistenFn>;
  onUnblock(handler: (event: UnblockEvent) => void): Promise<UnlistenFn>;
  onNotificationFocus(handler: (event: NotificationFocus) => void): Promise<UnlistenFn>;
  onUpdate(handler: (event: UpdateEvent) => void): Promise<UnlistenFn>;
  onUpload(handler: (event: UploadEvent) => void): Promise<UnlistenFn>;
  onNavigate(handler: (event: NavigateEvent) => void): Promise<UnlistenFn>;
}

export function createTauriTransport(): Transport {
  return {
    async invoke(command, request) {
      return invoke<unknown>(command, { request });
    },
    async listen(event, handler) {
      return listen<EventMap[typeof event]>(event, (message) => handler(message.payload));
    },
  };
}

function clearRetiredPluginFlags(digests: readonly string[] | undefined): void {
  if (typeof window === "undefined") return;
  for (const digest of digests ?? []) window.localStorage.removeItem(`agendar.plugin-hang.v1:${digest}`);
}

export function createClient(transport: Transport, mode: "tauri" | "fixture" = "tauri"): AgendarClient {
  async function call<T>(command: string, request: unknown): Promise<T> {
    const envelope = (await transport.invoke(command, request)) as ApiEnvelope<T>;
    if (!envelope || envelope.v !== 1) {
      throw new ApiError({
        code: "E_IO",
        message: tx("api.unreadable"),
        hint: tx("rs.retry"),
        retryable: true,
      });
    }
    if (!envelope.ok) throw new ApiError(envelope.error);
    return envelope.data;
  }

  return {
    mode,
    getSnapshot: () => call<Snapshot>("get_snapshot", {} satisfies GetSnapshotRequest),
    getSetupLocations: () =>
      call<GetSetupLocationsData>("get_setup_locations", {} satisfies EmptyRequest),
    getLocalConfig: () => call<LocalConfig>("get_local_config", {} satisfies EmptyRequest),
    getStorageUsage: () => call<StorageUsage>("get_storage_usage", {} satisfies EmptyRequest),
    getProject: (request) => call<GetProjectData>("get_project", request),
    search: (request) => call<SearchData>("search", request),
    prepareAnswer: (request) => call<PrepareAnswerData>("prepare_answer", request),
    answerDecision: (request) => call<AnswerDecisionData>("answer_decision", request),
    reviewDelivery: (request) => call<ReviewDeliveryData>("review_delivery", request),
    resolveRescue: (request) => call<ResolveRescueData>("resolve_rescue", request),
    updateProject: (request) => call<EventResultData>("update_project", request),
    updateFeature: (request) => call<EventResultData>("update_feature", request),
    dropSteps: (request) => call<DropStepsData>("drop_steps", request),
    closeSteps: (request) => call<DropStepsData>("close_steps", request),
    reopenSteps: (request) => call<DropStepsData>("reopen_steps", request),
    trackWindow: (request) => call<EventResultData>("track_window", request),
    setPolicy: (request) => call<EventResultData>("set_policy", request),
    setRule: (request) => call<EventResultData>("set_rule", request),
    readReport: (request) => call<ReadReportData>("read_report", request),
    reportAnnotations: (project, docSha256) =>
      call<ReportAnnotationsView>("report_annotations", {
        project,
        doc_sha256: docSha256,
      } satisfies ReportAnnotationsRequest),
    approveCheck: (request) => call<ApproveCheckData>("approve_check", request),
    runCheck: (request) => call<RunCheckData>("run_check", request),
    setPreferences: (request) => call<SetPreferencesData>("set_preferences", request),
    snoozeNeed: (request) => call<SnoozeNeedData>("snooze_need", request),
    dismissNeed: (request) => call<SetPreferencesData>("dismiss_need", request),
    configureVault: (request) => call<ConfigureVaultData>("configure_vault", request),
    installLocal: (request) => call<InstallLocalData>("install_local", request),
    linkRepo: (request) => call<LinkRepoData>("link_repo", request),
    unlinkRepo: (request) => call<UnlinkRepoData>("unlink_repo", request),
    testNotice: () => call<TestNoticeData>("test_notice", {} satisfies EmptyRequest),
    openReport: (request) => call<OpenReportData>("open_report", request),
    getBindings: () => call<GetBindingsData>("get_bindings", {} satisfies EmptyRequest),
    setBinding: (request) => call<SetBindingData>("set_binding", request),
    skill: (request) => call<SkillData>("skill", request),
    bindAll: () => call<BindAllData>("set_binding", { action: "bind_all" } satisfies BindAllRequest),
    showMain: async (target) => {
      await call<Record<string, never>>("show_main", target ?? ({} satisfies EmptyRequest));
    },
    hidePopover: async () => {
      await call<Record<string, never>>("hide_popover", {} satisfies EmptyRequest);
    },
    windowChrome: () => call<WindowChrome>("window_chrome", {} satisfies EmptyRequest),
    setGlassRegions: async (regions, tint) => {
      await call<Record<string, never>>("set_glass_regions", tint ? { regions, tint } : { regions });
    },
    openPreview: (request) => call<OpenPreviewData>("open_preview", request),
    checkUpdates: () => call<CheckUpdatesData>("check_updates", {} satisfies EmptyRequest),
    openRelease: () => call<OpenReleaseData>("open_release", {} satisfies EmptyRequest),
    mailFile: (request) => call<void>("mail_file", request),
    openUrl: (request) => call<OpenUrlData>("open_url", request),
    adjustResource: (request) => call<{ event_id: string }>("adjust_resource", request),
    requestPoint: (request) => call<{ event_id: string }>("request_point", request),
    mailPost: (request) => call<MailPostData>("mail_post", request),
    mailEdit: (request) => call<MailEditData>("mail_edit", request),
    mailReact: (request) => call<EventResultData>("mail_react", request),
    mailSetStatus: (request) => call<MailSetStatusData>("mail_set_status", request),
    mailArchive: (request) => call<MailArchiveData>("mail_archive", request),
    mailDelete: (request) => call<MailDeleteData>("mail_delete", request),
    mailMarkRead: (request) => call<MailMarkReadData>("mail_mark_read", request),
    mailSetTags: (request) => call<MailSetTagsData>("mail_set_tags", request),
    mailMergeTags: (request) => call<MailMergeTagsData>("mail_merge_tags", request),
    mailHandoffAction: (request) => call<MailHandoffActionData>("mail_handoff_action", request),
    requestWake: (request) => call<RequestWakeData>("request_wake", request),
    getWakeConfig: () => call<WakeConfigResponse>("get_wake_config", {} satisfies EmptyRequest),
    setWakeConfig: (request) => call<WakeConfigResponse>("set_wake_config", request),
    listThemePacks: async () => {
      const data = await call<ListThemePacksData>("list_theme_packs", {} satisfies EmptyRequest);
      clearRetiredPluginFlags(data.retired_digests);
      return data.packs;
    },
    listStandalonePlugins: async () => {
      const data = await call<ListStandalonePluginsData>("list_standalone_plugins", {} satisfies EmptyRequest);
      clearRetiredPluginFlags(data.retired_digests);
      return data;
    },
    setPluginAttachment: (request) =>
      call<ListStandalonePluginsData>("set_plugin_attachment", request),
    removeStandalonePlugin: (request) =>
      call<ListStandalonePluginsData>("remove_standalone_plugin", request),
    onChanged: (handler) => transport.listen("agendar://changed", handler),
    onHealth: (handler) => transport.listen("agendar://health", handler),
    onUnblock: (handler) => transport.listen("agendar://unblock", handler),
    onNotificationFocus: (handler) =>
      transport.listen("agendar://notification-focus", handler),
    onUpdate: (handler) => transport.listen("agendar://update", handler),
    onUpload: (handler) => transport.listen("agendar://upload", handler),
    onNavigate: (handler) => transport.listen("agendar://navigate", handler),
  };
}

function hasTauriRuntime(): boolean {
  if (typeof window === "undefined") return false;
  const scope = window as unknown as Record<string, unknown>;
  return "__TAURI_INTERNALS__" in scope || "__TAURI__" in scope;
}

export async function resolveClient(): Promise<AgendarClient> {
  const dataset = import.meta.env.VITE_AGENDAR_FIXTURES;
  const fixturesRequested = import.meta.env.DEV && (dataset === "1" || dataset === "showcase");
  if (fixturesRequested && !hasTauriRuntime()) {
    const { createFixtureTransport } = await import("../dev/fixtureTransport");
    const fixtures = createFixtureTransport(dataset === "showcase" ? "showcase" : "test");
    const transport: Transport = {
      invoke: async (command, request) => structuredClone(await fixtures.invoke(command, request)),
      listen: (event, handler) => fixtures.listen(event, handler),
    };
    return createClient(transport, dataset === "showcase" ? "tauri" : "fixture");
  }
  return createClient(createTauriTransport(), "tauri");
}

export function surfaceFromLocation(search: string): Surface {
  return new URLSearchParams(search).get("surface") === "popover" ? "popover" : "main";
}
