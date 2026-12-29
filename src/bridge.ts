import { invoke, isTauri } from '@tauri-apps/api/core';
import type { BookmarkDestination } from './bookmarkDestination';
export { recoveryCommittedReopenRequired } from './recoveryErrors';
export type { RecoveryCommittedReopenRequired } from './recoveryErrors';
import type { DocumentInfo, PageEdit } from './model';
import type { DocumentPageLabels } from './pageLabels';
export const native = isTauri();
export type RecoveryOffer = { revision: number; currentPage: number };
export type PasswordChallenge = { status: 'password_required'; request_id: number; name: string; incorrect: boolean };
export type RecoveryBlocked = { kind: 'newer' | 'damaged' | 'unrestorable' | 'unlisted' | 'protected'; notice: string };
export type OpenResult = { status: 'opened'; document: DocumentInfo; recovery?: RecoveryOffer | null; blocked?: RecoveryBlocked | null; notice?: string | null; view_only?: string | null } | PasswordChallenge;
export async function openDocument(example = false): Promise<OpenResult | null> {
  if (!native) throw new Error('Open the Windows desktop application to load a PDF. This browser view previews the workspace only.');
  return example ? { status: 'opened', document: await invoke<DocumentInfo>('open_example') } : invoke<OpenResult | null>('open_document');
}
/** Settles once the PDF worker has finished its start, which may tidy or wait for the crash-recovery folder. */
export const engineStarted = () => invoke<void>('engine_started');
export const closeDocument = (id: number) => invoke<void>('close_document', { id });
export const retryPdfEngine = (id: number) => invoke<void>('retry_pdf_engine', { id });
export const reopenDocument = (path: string) => invoke<OpenResult>('reopen_document', { path });
export type RecoveryCheckpointReceipt = { documentId: number; revision: number; currentPage: number };
export type RecoveryDiscardReceipt = { documentId: number; revision: number };
export type RecoveryRestoreResult = { document: DocumentInfo; currentPage: number };
export const checkpointRecovery = (id: number, revision: number, currentPage: number) => invoke<RecoveryCheckpointReceipt>('checkpoint_recovery', { id, revision, currentPage });
export const discardRecovery = (id: number, revision: number) => invoke<RecoveryDiscardReceipt>('discard_recovery', { id, revision });
export const setAsideRecovery = (id: number) => invoke<number[]>('set_aside_recovery', { id });
export const showQuarantineFolder = () => invoke<null>('show_quarantine_folder');
export const restoreRecovery = () => invoke<RecoveryRestoreResult | null>('restore_recovery');
export const keepRecoveredEdits = (id: number, revision: number) => invoke<RecoveryRestoreResult>('keep_recovered_edits', { id, revision });
export const openOriginal = (id: number, revision: number) => invoke<DocumentInfo>('open_original', { id, revision });
export const unlockDocument = (requestId: number, password: string) => invoke<OpenResult>('unlock_document', { requestId, password });
export const ownerUnlockDocument = (id: number, revision: number, password: string) => invoke<void>('owner_unlock_document', { id, revision, password });
export const cancelPasswordRequest = (requestId: number) => invoke<void>('cancel_password_request', { requestId });
export type OcrCapability = {
  available: boolean; reason: string | null; language: 'eng' | null;
  searchablePdfAvailable: boolean; searchablePdfReason: string | null; searchablePdfDpi: number | null;
  searchablePdfMaxPages: number; searchablePdfMaxPixels: number; searchablePdfMaxWords: number;
  searchablePdfMaxTextBytes: number; searchablePdfCharacters: string | null;
};
export type OcrRequest = { requestId: string; id: number; revision: number; page: number };
export type OcrReceipt = { status: 'recognized' | 'no_text'; requestId: string; documentId: number; revision: number; page: number; dpi: 150; language: 'eng'; width: number; height: number; text: string };
export type OcrCancelAck = { requestId: string; status: 'cancelled' | 'already_cancelled' | 'finished' };
export const ocrCapability = () => invoke<OcrCapability>('ocr_capability');
export const recognizePageOcr = (request: OcrRequest) => invoke<OcrReceipt>('recognize_page_ocr', request);
export const cancelPageOcr = (requestId: string) => invoke<OcrCancelAck>('cancel_page_ocr', { requestId });
export type SearchableOcrCopyRequest = { requestId: string; documentId: number; revision: number };
export type SearchableKeepSummary = { pages: number; withText: number; leftOutWords: number; notDone: { page: number; reason: string }[]; notDoneCount: number };
export type SearchableKeepJob = { id: string; sourceName: string; destination: string; progress:
  | { state: 'running'; phase: 'reading' | 'writing' | 'checking' | 'saving' | null; done: number; total: number }
  | { state: 'saved'; summary: SearchableKeepSummary }
  | { state: 'paused'; reason: string }
  | { state: 'failed'; reason: string }
  | { state: 'cancelled'; note: string | null } };
export type SearchableKept = { id: string; sourceName: string | null; takenAt: number | null; tryAgain: boolean };
export type SearchableKeepStatus = { available: boolean; job: SearchableKeepJob | null; kept: SearchableKept[]; keptDays: number };
export const searchableKeepStatus = () => invoke<SearchableKeepStatus>('searchable_keep_status');
export const startSearchableKeep = (documentId: number, revision: number, name: string) => invoke<SearchableKeepStatus | null>('start_searchable_keep', { documentId, revision, name });
export const resumeSearchableKeep = (id: string, name: string | null) => invoke<SearchableKeepStatus | null>('resume_searchable_keep', { id, name });
export const pauseSearchableKeep = () => invoke<SearchableKeepStatus>('pause_searchable_keep');
export const cancelSearchableKeep = () => invoke<SearchableKeepStatus>('cancel_searchable_keep');
export const dismissSearchableKeep = () => invoke<SearchableKeepStatus>('dismiss_searchable_keep');
export const discardSearchableKeep = (id: string) => invoke<SearchableKeepStatus>('discard_searchable_keep', { id });
export const createSearchableOcrCopy = (request: SearchableOcrCopyRequest) => invoke<SavedCopy | null>('create_searchable_ocr_copy', request);
export type LargeOcrPauseReason = { kind: 'user' } | { kind: 'sizeLimit' } | { kind: 'engineFailing' | 'document' | 'disk' | 'publish'; message: string };
export type LargeOcrPageReport = { page: number; outcome: 'text' | 'imageOnly' | 'placeholder'; issue: 'none' | 'timedOut' | 'engineStopped' | 'engineOutputRefused' | 'renderFailed' | 'tooManyCharacters' | 'internalError'; reducedResolution: boolean; droppedWords: number };
export type LargeOcrProgress = { state: 'preparing' | 'running' | 'finalising' | 'published' | 'paused' | 'cancelled'; pagesDone: number; pageCount: number; workers: number; issues: number; bytesWritten: number; projectedBytes: number | null; sizeWarning: boolean; secondsLeft: number | null; inParts: boolean; part: number };
export type LargeOcrPart = { path: string; firstPage: number; pages: number; bytes: number };
export type LargeOcrJob = { job: string; sourceName: string; destination: string; running: boolean; progress: LargeOcrProgress; pauseReason: LargeOcrPauseReason | null; report: LargeOcrPageReport[]; interrupted: boolean; discardOnly: boolean; partsUnknown: boolean; parts: LargeOcrPart[] };
export type LargeOcrStatus = { available: boolean; reason: string | null; maxPages: number; job: LargeOcrJob | null; leftover: { folders: string[]; message: string } | null };
export const largeOcrStatus = () => invoke<LargeOcrStatus>('large_ocr_status');
export const startLargeOcr = (documentId: number, revision: number) => invoke<LargeOcrStatus | null>('start_large_ocr', { documentId, revision });
export const resumeLargeOcr = (job: string, documentId: number, revision: number) => invoke<LargeOcrStatus>('resume_large_ocr', { job, documentId, revision });
export const saveLargeOcrInParts = (job: string, documentId: number | null, revision: number | null) => invoke<LargeOcrStatus>('save_large_ocr_in_parts', { job, documentId, revision });
export const relocateLargeOcr = (job: string, documentId: number | null, revision: number | null) => invoke<LargeOcrStatus | null>('relocate_large_ocr', { job, documentId, revision });
export const pauseLargeOcr = () => invoke<LargeOcrStatus>('pause_large_ocr');
export const cancelLargeOcr = (job: string, keepSavedParts = false) => invoke<LargeOcrStatus>('cancel_large_ocr', { job, keepSavedParts });
export const dismissLargeOcr = () => invoke<LargeOcrStatus>('dismiss_large_ocr');
export const closeLargeOcrLeftover = (folders: string[], stopTrying: boolean) => invoke<LargeOcrStatus>('close_large_ocr_leftover', { folders, stopTrying });
export type PrintResult = { status: 'cancelled' } | { status: 'submitted'; pages: number };
export const printDocument = (id: number, revision: number, currentPage: number, requestId: string) => invoke<PrintResult>('print_document', { id, revision, currentPage, requestId });
export const cancelPrint = (requestId: string) => invoke<void>('cancel_print', { requestId });
export type DocumentPropertiesInfo = {
  version: string | null; source_size_bytes: number; page_count: number;
  metadata: { name: string; value: string; truncated: boolean }[];
  page_dimensions: { width_points: number; height_points: number; count: number }[];
  page_dimensions_truncated: boolean;
  security: { encrypted: boolean | null; handler_revision: number | null; print_high_quality: boolean | null; print_low_quality_only: boolean | null; modify_contents: boolean | null; assemble_document: boolean | null; fill_existing_forms: boolean | null };
  reported_signature_count: number | null; signature_validation: 'not_performed';
};
export const documentProperties = (id: number, revision: number) => invoke<DocumentPropertiesInfo>('document_properties', { id, revision });
export type AttachmentInfo = { id: string; name: string; extension: string | null; risky: boolean; size: number | null; sizeStated: boolean; description: string | null; modified: string | null; page: number | null; annotation: boolean; unavailable: string | null };
export type AttachmentList = { items: AttachmentInfo[]; truncated: boolean };
export type AttachmentReceipt = { fileName: string; bytes: number; marked: boolean; statedBytes: number | null };
export const documentAttachments = (id: number, revision: number) => invoke<AttachmentList>('document_attachments', { id, revision });
export const saveAttachment = (id: number, revision: number, attachment: string) => invoke<AttachmentReceipt | null>('save_attachment', { id, revision, attachment });
export const documentPageLabels = (id: number, revision: number) => invoke<DocumentPageLabels>('document_page_labels', { id, revision });
export type PageLabelStyle = 'decimal' | 'roman_upper' | 'roman_lower' | 'alpha_upper' | 'alpha_lower';
export type PageLabelRange = { start_page: number; end_page: number; style: PageLabelStyle | null; prefix: string; first: number; first_label: string; last_label: string };
export type PageLabelEditView = { editable: boolean; reason: string | null; version: number; page_count: number; ranges: PageLabelRange[]; can_undo: boolean; can_redo: boolean; changed: boolean };
export type PageLabelEditResult = { view: PageLabelEditView; document: DocumentInfo };
export type PageLabelOp = { kind: 'set'; start_page: number; style: PageLabelStyle | null; prefix: string; first: number } | { kind: 'delete'; start_page: number } | { kind: 'undo' | 'redo' };
export const editPageLabels = (id: number, revision: number, change: { version: number; op: PageLabelOp } | null, currentPage = 0) => invoke<PageLabelEditResult>('edit_page_labels', { id, revision, version: change?.version ?? null, op: change?.op ?? null, currentPage });
export const dependencyNotices = () => invoke<string>('dependency_notices');
export const pageText = (id: number, page: number, revision: number) => invoke<string>('page_text', { id, page, revision });
export type PageTextGeometry = {
  id: number; page: number; revision: number; status: 'ok' | 'unsupported'; truncated: boolean;
  characters: { text: string; bounds: { x: number; y: number; width: number; height: number } | null; angle: number }[];
  reason: string | null;
};
export const pageTextGeometry = (id: number, page: number, revision: number) => invoke<PageTextGeometry>('page_text_geometry', { id, page, revision });
export type BookmarkList = { items: { title: string; page: number | null; depth: number; destination?: BookmarkDestination | null }[]; truncated: boolean; edited?: boolean };
export const documentBookmarks = (id: number, revision: number) => invoke<BookmarkList>('document_bookmarks', { id, revision });
export type BookmarkEditEntry = { uid: number; title: string; depth: number; page: number | null; open: boolean; has_children: boolean; added: boolean };
export type BookmarkEditView = { editable: boolean; reason: string | null; version: number; entries: BookmarkEditEntry[]; can_undo: boolean; can_redo: boolean; changed: boolean };
export type BookmarkEditResult = { view: BookmarkEditView; document: DocumentInfo };
export type BookmarkOp = { kind: 'add'; page: number; title: string; after: number | null } | { kind: 'rename'; uid: number; title: string } | { kind: 'delete' | 'move_up' | 'move_down' | 'indent' | 'outdent'; uid: number } | { kind: 'set_open'; uid: number; open: boolean } | { kind: 'undo' | 'redo' };
export const editBookmarks = (id: number, revision: number, change: { version: number; op: BookmarkOp } | null, currentPage = 0) => invoke<BookmarkEditResult>('edit_bookmarks', { id, revision, version: change?.version ?? null, op: change?.op ?? null, currentPage });
export const editPages = (id: number, revision: number, edit: PageEdit, currentPage: number) => invoke<DocumentInfo>('edit_pages', { id, revision, edit, currentPage });
export type SavedCopy = { path: string; document: DocumentInfo };
export const saveCopy = (id: number, revision: number, pages?: number[]) => invoke<SavedCopy | null>('save_copy', { id, revision, pages: pages ?? null });
export type CreatePdfOptions = { pageSize: 'letter' | 'a4'; orientation: 'auto' | 'portrait' | 'landscape'; marginPoints: number };
export const createPdfFromImage = (options: CreatePdfOptions) => invoke<SavedCopy | null>('create_pdf_from_image', { options });
export type ImagePdfSource = { sourceId: string; name: string };
export type ImagePdfSelection = { selectionId: string; sources: ImagePdfSource[] };
export const chooseImagePdfSources = (replaceSelectionId?: string) => invoke<ImagePdfSelection | null>('choose_image_pdf_sources', { replaceSelectionId: replaceSelectionId ?? null });
export const createPdfFromImages = (selectionId: string, sourceIds: string[], options: CreatePdfOptions) => invoke<SavedCopy | null>('create_pdf_from_images', { selectionId, sourceIds, options });
export const cancelImagePdfSources = (selectionId: string) => invoke<void>('cancel_image_pdf_sources', { selectionId });
export type ImageReplacementTarget = { selectionId:string;documentId:number;revision:number;page:number;displayWidth:number;displayHeight:number;pixelWidth:number;pixelHeight:number;acceptedFormats:['png','jpeg'];mode:'newCopy' };
export const inspectImageReplacementTarget=(documentId:number,revision:number,page:number)=>invoke<ImageReplacementTarget>('inspect_image_replacement_target',{documentId,revision,page});
export const replacePdfImageCopy=(selectionId:string,documentId:number,revision:number)=>invoke<SavedCopy|null>('replace_pdf_image_copy',{selectionId,documentId,revision});
export const cancelImageReplacement=(selectionId:string)=>invoke<void>('cancel_image_replacement',{selectionId});
export type TextReplacementTarget={selectionId:string;documentId:number;revision:number;page:number;runId:'run-0';text:string;bounds:{x:number;y:number;width:number;height:number};maxBytes:number;mode:'newCopy'};
export const inspectTextReplacementTarget=(documentId:number,revision:number,page:number)=>invoke<TextReplacementTarget>('inspect_text_replacement_target',{documentId,revision,page});
export const replacePdfTextCopy=(selectionId:string,documentId:number,revision:number,runId:string,replacement:string)=>invoke<SavedCopy|null>('replace_pdf_text_copy',{selectionId,documentId,revision,runId,replacement});
export const cancelTextReplacement=(selectionId:string)=>invoke<void>('cancel_text_replacement',{selectionId});
export type PageImageFormat = 'png' | 'jpeg';
export type PageImageExportRequest = { id: number; revision: number; page: number; dpi: 72 | 150 | 300; format?: PageImageFormat };
export type PageImageExport = { path: string; documentId: number; revision: number; page: number; dpi: number; width: number; height: number; format: PageImageFormat };
export const exportPageImage = (request: PageImageExportRequest) => invoke<PageImageExport | null>('export_page_image', request);
export type RasterRedactionRect = { x: number; y: number; width: number; height: number };
export type RedactionMarks = { id: number; revision: number; pages: { page: number; rectangles: RasterRedactionRect[] }[] };
export type RedactionMarkRef = { page: number; mark: number };
/** `edges`: marks with something running on past their edge. `tooLarge`: pages the OCR engine cannot read. `unclear`: marked pages that get no text because of their tilt. */
export type RedactionReview = { edges: RedactionMarkRef[]; tooLarge: number[]; unclear: number[]; textAvailable: boolean };
/** `searchable`: null for a copy of pictures only, otherwise the pages the user agreed to leave without text. */
export type RedactDocumentRequest = RedactionMarks & { reviewed: RedactionMarkRef[]; searchable: number[] | null };
export type RedactionOutcome = { kind: 'saved'; saved: SavedCopy; searchable: boolean; leftOut: number; imageOnly: number[] } | { kind: 'textFailed'; reason: string };
export type RedactionProgress = { phase: 'reviewing' | 'pages' | 'checking' | 'saving'; pagesDone: number; pageCount: number; bytesWritten: number; projectedBytes: number | null };
export const redactionProgress = () => invoke<RedactionProgress | null>('redaction_progress');
export const cancelRedaction = () => invoke<boolean>('cancel_redaction');
export const reviewRedaction = (marks: RedactionMarks) => invoke<RedactionReview>('review_redaction', marks);
export const redactDocument = (request: RedactDocumentRequest) => invoke<RedactionOutcome | null>('redact_document', request);
export type FormTextField = { kind: 'text'; fieldId: string; name: string; label?: string | null; page: number; value: string; maxLength: number | null };
export type FormCheckboxField = { kind: 'checkbox'; fieldId: string; name: string; label?: string | null; page: number; checked: boolean };
export type FormRadioField = { kind: 'radio'; fieldId: string; name: string; label?: string | null; page: number; options: { optionId: string; label: string }[]; selectedOptionId: string | null };
export type FormChoiceField = { kind: 'choice'; fieldId: string; name: string; label?: string | null; page: number; presentation: 'dropdown' | 'list'; options: { optionId: string; label: string }[]; selectedOptionId: string | null; multiple: boolean; editable: boolean; selectedOptionIds: string[]; text: string };
export type FormField = FormTextField | FormCheckboxField | FormRadioField | FormChoiceField;
export type FormPatch = { fieldId: string; kind: 'text'; value: string } | { fieldId: string; kind: 'checkbox'; checked: boolean } | { fieldId: string; kind: 'radio'; optionId: string } | { fieldId: string; kind: 'choice'; optionId: string | null } | { fieldId: string; kind: 'choices'; optionIds: string[] } | { fieldId: string; kind: 'combo'; text: string };
export type DocumentFormFields = { documentId: number; revision: number; status: 'supported' | 'unsupported'; reason: string | null; input: 'printable-latin1'; valueByteLimit: number; fields: FormField[] };
export const documentFormFields = (id: number, revision: number) => invoke<DocumentFormFields>('document_form_fields', { id, revision });
export const fillFormCopy = (id: number, revision: number, values: FormPatch[]) => invoke<SavedCopy | null>('fill_form_copy', { id, revision, values });
/** Page numbers count from 0. */
export type ComparedFile = { pageCount: number; unsaved: boolean; compared: number[]; noText: number[]; unreliable: number[]; unreadable: number[]; overLimit: number[] };
export type TextChange = { oldPages: [number, number]; newPages: [number, number]; before: string; oldText: string; newText: string; after: string; uncertain: boolean };
export type TextComparison = { old: ComparedFile; new: ComparedFile; hasText: boolean; changes: TextChange[]; changeCount: number; coarse: boolean; limit: 'pages' | 'text' | 'time' | null };
export type ComparisonProgress = { comparing: boolean; pagesDone: number; pageCount: number };
export const compareDocuments = (old: { id: number; revision: number }, next: { id: number; revision: number }) => invoke<TextComparison>('compare_documents', { old, new: next });
export const comparisonProgress = () => invoke<ComparisonProgress | null>('comparison_progress');
export const cancelComparison = () => invoke<void>('cancel_comparison');
/** What one of the two files loses: `question` is asked before saving, `note` is told after it. */
export type Losses = { question: string[]; note: string[] };
export type AcceptedLosses = [string[], string[]];
export const copyLosses = (first: { id: number; revision: number }, second: { id: number; revision: number }, replaced: [number, number] | null) => invoke<[Losses, Losses]>('copy_losses', { first, second, replaced });
export const combineDocuments = (first: { id: number; revision: number }, second: { id: number; revision: number }, accepted: AcceptedLosses) => invoke<SavedCopy | null>('combine_documents', { first, second, accepted });
export const insertPagesCopy = (target: { id: number; revision: number }, donor: { id: number; revision: number }, at: number, accepted: AcceptedLosses) => invoke<SavedCopy | null>('insert_pages_copy', { target, donor, at, accepted });
export const replacePagesCopy = (target: { id: number; revision: number }, donor: { id: number; revision: number }, start: number, count: number, accepted: AcceptedLosses) => invoke<SavedCopy | null>('replace_pages_copy', { target, donor, start, count, accepted });
export type CommentRect = { x: number; y: number; width: number; height: number };
export type CommentNote = { id: string; page: number; rect: CommentRect | null; contents: string };
export type DocumentComments = { documentId: number; revision: number; status: 'supported' | 'unsupported'; reason: string | null; notes: CommentNote[] };
export const documentComments = (id: number, revision: number) => invoke<DocumentComments>('document_comments', { id, revision });
export const createComment = (id: number, revision: number, page: number, rect: CommentRect, contents: string, currentPage: number) => invoke<DocumentInfo>('create_comment', { id, revision, page, rect, contents, currentPage });
export const updateComment = (id: number, revision: number, noteId: string, contents: string, currentPage: number) => invoke<DocumentInfo>('update_comment', { id, revision, noteId, contents, currentPage });
export const deleteComment = (id: number, revision: number, noteId: string, currentPage: number) => invoke<DocumentInfo>('delete_comment', { id, revision, noteId, currentPage });
export type Annotation = { id: string; kind: 'note' | 'highlight'; page: number; rect: CommentRect | null; quads?: CommentRect[] | null; contents: string | null };
export type ShapeReason = { code: string; text: string };
export type ShapeOffer = { allowed: boolean; reason: ShapeReason | null };
export type AnnotationRef = { number: number; generation: number };
export type ShapeAccess = { object: AnnotationRef | null; rect: CommentRect | null; move: ShapeOffer; style: ShapeOffer; unseen?: boolean; line?: [ShapePoint, ShapePoint]; arrow?: boolean; held?: ShapeReason };
export type ViewOnlyAnnotation = { page: number; subtype: string; author: string | null; subject: string | null; contents: string | null; modified: string | null; reply: boolean; shape?: ShapeAccess; textBox?: TextBoxAccess };
/** What may be changed in another app's text box: its place, its text and fill (`edit`), and its text colour. */
export type TextBoxAccess = { object: AnnotationRef | null; rect: CommentRect | null; move: ShapeOffer; edit: ShapeOffer; textColour: ShapeOffer; unseen?: boolean; held?: ShapeReason };
/** A text box's values. `overflow` says this app's layout of the text is cut by the box. */
export type TextBoxValues = { text: string; font: string; size: number; textColour: number[]; fill: number[]; opacity: number; align: 'left' | 'centre' | 'right'; rotation: number; overflow: boolean };
/** One of the app's own text boxes, in displayed fractions of the shown page. */
export type AppTextBox = { id: string; page: number; rect: CommentRect | null } & TextBoxValues;
/** Values left out are the native defaults for a new box, and stay as they are on an existing one. */
export type TextBoxInput = { rect: CommentRect; text: string; size?: number; textColour?: number[]; fill?: number[] };
export type TextBoxEditInput = { text?: string; textColour?: number[]; fill?: number[] };
export type DrawingStyle = { color: [number, number, number]; width: number; opacity: number };
export type Drawing = { id: string; page: number; rect: CommentRect | null } & DrawingStyle;
export type DrawingPoint = [number, number];
export type ShapeKind = 'square' | 'circle' | 'line' | 'polygon' | 'polyline';
export type ShapePoint = [number, number];
/** One of the app's own shapes, in displayed fractions of the shown page. */
export type AppShape = { id: string; page: number; kind: ShapeKind; rect: CommentRect | null; points: ShapePoint[]; stroke: number[]; interior: number[]; width: number; opacity: number; dash: number[] | null; endings: [string, string] };
export type ShapeInput = { kind: ShapeKind; rect?: CommentRect; points?: ShapePoint[]; stroke: number[]; interior: number[]; width: number; opacity: number; dash?: number[]; endings?: [string, string] };
export type ShapeStyleInput = { stroke?: number[]; interior?: number[]; width?: number; endings?: [string, string] };
export type DocumentAnnotations = { documentId: number; revision: number; status: 'supported' | 'unsupported'; reason: string | null; annotations: Annotation[]; drawings: Drawing[]; shapes?: AppShape[]; textBoxes?: AppTextBox[]; viewOnly: ViewOnlyAnnotation[]; viewOnlyTruncated: number; tagged?: boolean };
export const createShape = (id: number, revision: number, page: number, shape: ShapeInput, currentPage: number) => invoke<DocumentInfo>('create_shape', { id, revision, page, shape, currentPage });
export const updateShape = (id: number, revision: number, shapeId: string, shape: ShapeInput, currentPage: number) => invoke<DocumentInfo>('update_shape', { id, revision, shapeId, shape, currentPage });
export const deleteShape = (id: number, revision: number, shapeId: string, currentPage: number) => invoke<DocumentInfo>('delete_shape', { id, revision, shapeId, currentPage });
export const moveOtherShape = (id: number, revision: number, page: number, object: AnnotationRef, dx: number, dy: number, currentPage: number) => invoke<DocumentInfo>('move_other_shape', { id, revision, page, object, dx, dy, currentPage });
export const restyleOtherShape = (id: number, revision: number, page: number, object: AnnotationRef, style: ShapeStyleInput, currentPage: number) => invoke<DocumentInfo>('restyle_other_shape', { id, revision, page, object, style, currentPage });
export const createTextBox = (id: number, revision: number, page: number, textBox: TextBoxInput, currentPage: number) => invoke<DocumentInfo>('create_text_box', { id, revision, page, textBox, currentPage });
export const updateTextBox = (id: number, revision: number, textBoxId: string, textBox: TextBoxInput, currentPage: number) => invoke<DocumentInfo>('update_text_box', { id, revision, textBoxId, textBox, currentPage });
export const deleteTextBox = (id: number, revision: number, textBoxId: string, currentPage: number) => invoke<DocumentInfo>('delete_text_box', { id, revision, textBoxId, currentPage });
export const moveOtherTextBox = (id: number, revision: number, page: number, object: AnnotationRef, dx: number, dy: number, currentPage: number) => invoke<DocumentInfo>('move_other_text_box', { id, revision, page, object, dx, dy, currentPage });
export const editOtherTextBox = (id: number, revision: number, page: number, object: AnnotationRef, edit: TextBoxEditInput, currentPage: number) => invoke<DocumentInfo>('edit_other_text_box', { id, revision, page, object, edit, currentPage });
export const otherTextBox = (id: number, revision: number, page: number, object: AnnotationRef) => invoke<TextBoxValues>('other_text_box', { id, revision, page, object });
/** Something placed with Fill & Sign and not yet saved. `rect` is in displayed fractions of the shown page, not clipped; `turned` counts the clockwise quarter turns it lies from upright. */
export type PlacedMark = { id: string; page: number; rect: CommentRect | null; turned: number; kind: 'text' | 'tick' | 'cross' | 'dot' | 'line' | 'box' | 'signatureText' | 'signatureDrawing' | 'signaturePicture'; colour: number[]; text?: string; size?: number; line?: number };
/** `reason` says why this PDF cannot take any, when it was asked for. */
export type MarkList = { documentId: number; revision: number; reason: string | null; unprotected: boolean; marks: PlacedMark[] };
/** The upper-left corner in displayed fractions. Text takes no width and height: its box is made as large as it needs. */
export type MarkInput = { x: number; y: number; width?: number; height?: number; colour: number[]; kind: { text: { text: string; size: number } } | { tick: { width: number } } | { cross: { width: number } } | { dot: Record<string, never> } | { signatureText: { text: string; size: number } } | { signatureDrawing: { strokes: ShapePoint[][]; width: number } } | { signaturePicture: { picture: string } } };
export type MarkChange = { x?: number; y?: number; width?: number; height?: number; colour?: number[]; text?: string; size?: number; line?: number };
export type MarkNotice = { page: number; id: string; kind: 'hidden' | 'partlyHidden' | 'covered' };
export type SignaturePicture = { picture: string; width: number; height: number };
export const documentMarks = (id: number, revision: number, check: boolean) => invoke<MarkList>('document_marks', { id, revision, check });
export const checkMarks = (id: number, revision: number) => invoke<{ marks: number; notices: MarkNotice[] }>('check_marks', { id, revision });
export const placeMark = (id: number, revision: number, page: number, mark: MarkInput, currentPage: number) => invoke<DocumentInfo>('place_mark', { id, revision, page, mark, currentPage });
export const updateMark = (id: number, revision: number, markId: string, change: MarkChange, currentPage: number) => invoke<DocumentInfo>('update_mark', { id, revision, markId, change, currentPage });
export const deleteMark = (id: number, revision: number, markId: string, currentPage: number) => invoke<DocumentInfo>('delete_mark', { id, revision, markId, currentPage });
export const chooseSignaturePicture = () => invoke<SignaturePicture | null>('choose_signature_picture');
export const signaturePicturePreview = (picture: string) => invoke<ArrayBuffer>('signature_picture_preview', { picture });
export const forgetSignaturePicture = () => invoke<void>('forget_signature_picture');
export const createDrawing = (id: number, revision: number, page: number, strokes: DrawingPoint[][], style: DrawingStyle, currentPage: number) => invoke<DocumentInfo>('create_drawing', { id, revision, page, strokes, style: { color: style.color, width: style.width, opacity: style.opacity }, currentPage });
export const deleteDrawing = (id: number, revision: number, drawingId: string, currentPage: number) => invoke<DocumentInfo>('delete_drawing', { id, revision, drawingId, currentPage });
export const moveDrawing = (id: number, revision: number, drawingId: string, dx: number, dy: number, currentPage: number) => invoke<DocumentInfo>('move_drawing', { id, revision, drawingId, dx, dy, currentPage });
export const restyleDrawing = (id: number, revision: number, drawingId: string, style: DrawingStyle, currentPage: number) => invoke<DocumentInfo>('restyle_drawing', { id, revision, drawingId, style: { color: style.color, width: style.width, opacity: style.opacity }, currentPage });
export const documentAnnotations = (id: number, revision: number) => invoke<DocumentAnnotations>('document_annotations', { id, revision });
export const createHighlight = (id: number, revision: number, page: number, rect: CommentRect, contents: string | null, currentPage: number) => invoke<DocumentInfo>('create_highlight', { id, revision, page, rect, contents, currentPage });
export const createTextHighlight = (id: number, revision: number, page: number, start: number, end: number, contents: string | null, currentPage: number) => invoke<DocumentInfo>('create_text_highlight', { id, revision, page, start, end, contents, currentPage });
export const updateHighlight = (id: number, revision: number, annotationId: string, contents: string | null, currentPage: number) => invoke<DocumentInfo>('update_highlight', { id, revision, annotationId, contents, currentPage });
export const deleteHighlight = (id: number, revision: number, annotationId: string, currentPage: number) => invoke<DocumentInfo>('delete_highlight', { id, revision, annotationId, currentPage });
export type SplitOutput = { folder: string; files: { path: string; first_page: number; last_page: number; page_count: number }[] };
export const splitDocument = (id: number, revision: number, pagesPerFile: number) => invoke<SplitOutput | null>('split_document', { id, revision, pagesPerFile });
export type CropInsets = { top: number; right: number; bottom: number; left: number };
export const cropPage = (id: number, page: number, revision: number, rect: { x: number; y: number; width: number; height: number }, currentPage: number) => invoke<DocumentInfo>('crop_page', { id, page, revision, rect, currentPage });
export const cropPages = (id: number, revision: number, pages: number[], insets: CropInsets, currentPage: number) => invoke<DocumentInfo>('crop_pages', { id, revision, pages, insets, currentPage });
export const resetCrops = (id: number, revision: number, pages: number[], currentPage: number) => invoke<DocumentInfo>('reset_crops', { id, revision, pages, currentPage });
let renderTicket = Math.floor(Math.random() * 2 ** 40);
async function renderBytes(id: number, page: number, width: number, signal?: AbortSignal) {
  if (!signal) return invoke<ArrayBuffer>('render_page', { id, page, width });
  if (signal.aborted) throw 'Viewer render was cancelled.';
  const ticket = ++renderTicket;
  const cancel = () => { invoke('cancel_render', { ticket }).catch(() => undefined); };
  signal.addEventListener('abort', cancel, { once: true });
  try { return await invoke<ArrayBuffer>('render_page', { id, page, width, ticket }); }
  finally { signal.removeEventListener('abort', cancel); }
}
export async function renderPage(id: number, page: number, width: number, signal?: AbortSignal) {
  const bytes = await renderBytes(id, page, width, signal);
  return URL.createObjectURL(new Blob([bytes], { type: 'image/png' }));
}
