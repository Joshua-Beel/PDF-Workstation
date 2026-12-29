import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Undo2, Redo2 } from 'lucide-react';
import { ArrowDownToLine, ArrowUpRight, Bookmark, ChevronDown, ChevronLeft, ChevronRight, ChevronsUpDown, CircleHelp, Combine, File, FileCheck2, FileDiff, FileImage, FileOutput, FilePenLine, FilePlus2, Files, FolderOpen, Hand, Highlighter, Home, LayoutGrid, List, Maximize, Menu, MessageSquare, Minimize2, Minus, MoreHorizontal, MousePointer2, PanelLeftClose, Pencil, Plus, Printer, RotateCw, Save, ScanLine, Search, Shapes, ShieldCheck, Signature, SlidersHorizontal, Star, Sun, TextCursorInput, Type, X, ZoomIn, ZoomOut, type LucideIcon } from 'lucide-react';
import { closeDocument, cancelPasswordRequest, engineStarted, native, openDocument, reopenDocument, checkpointRecovery, restoreRecovery, keepRecoveredEdits, openOriginal, editPages, saveCopy, splitDocument, cropPages, resetCrops, combineDocuments, copyLosses, type AcceptedLosses, insertPagesCopy, replacePagesCopy, documentFormFields, fillFormCopy, documentAnnotations, documentPageLabels, createPdfFromImage, chooseImagePdfSources, createPdfFromImages, cancelImagePdfSources, inspectImageReplacementTarget, replacePdfImageCopy, cancelImageReplacement, inspectTextReplacementTarget, replacePdfTextCopy, cancelTextReplacement, exportPageImage, redactDocument, reviewRedaction, createComment, updateComment, deleteComment, createHighlight, createTextHighlight, updateHighlight, deleteHighlight, createSearchableOcrCopy, cancelPageOcr, startLargeOcr, startSearchableKeep, ocrCapability as getOcrCapability, type Annotation, type CommentRect, type CropInsets, type CreatePdfOptions, type DocumentAnnotations, type DocumentFormFields, type FormPatch, type ImageReplacementTarget, type TextReplacementTarget, type OcrCapability, type OpenResult, type PageImageExport, type PageImageExportRequest, type RedactionReview, type RasterRedactionRect, type SplitOutput, type SavedCopy, type RecoveryOffer } from './bridge';
import { checkMarks, discardRecovery, documentMarks, setAsideRecovery, showQuarantineFolder, type MarkNotice, type RecoveryBlocked } from './bridge';
import { recoveryCommittedReopenRequired } from './recoveryErrors';
import { clampPage, olderReply, toolGroups, type DocumentInfo, type PageEdit } from './model';
import { pageLabelDescription, pageLabelFor, validatePageLabels, type DocumentPageLabels } from './pageLabels';
import Viewer from './Viewer';
import Organizer from './Organizer';
import ConfirmDialog from './ConfirmDialog';
import Updates from './Updates';
import SearchPanel, { type ActiveSearch } from './SearchPanel';
import BookmarksPanel from './BookmarksPanel';
import AttachmentsPanel from './AttachmentsPanel';
import PageLabelsPanel from './PageLabelsPanel';
import type { BookmarkDestination } from './bookmarkDestination';
import PageText from './PageText';
import PageOcrDialog, { type PageOcrTarget } from './PageOcrDialog';
import SearchableOcrDialog from './SearchableOcrDialog';
import LargeOcrPanel from './LargeOcrPanel';
import SearchableKeepPanel, { SearchableKeepDialog } from './SearchableKeep';
import { validateSearchableOcrCapability, type SearchableOcrTarget } from './searchableOcr';
import PasswordDialog from './PasswordDialog';
import PrintDialog from './PrintDialog';
import DocumentProperties from './DocumentProperties';
import DependencyNotices from './DependencyNotices';
import { autofillOffFailed } from './autofillStatus';
import CombineDialog from './CombineDialog';
import ComparePanel from './ComparePanel';
import InsertPagesDialog from './InsertPagesDialog';
import ReplacePagesDialog from './ReplacePagesDialog';
import FillFormsDialog from './FillFormsDialog';
import CreatePdfDialog from './CreatePdfDialog';
import MultiImagePdfDialog from './MultiImagePdfDialog';
import ImageReplacementDialog from './ImageReplacementDialog';
import TextReplacementDialog from './TextReplacementDialog';
import ExportPageImageDialog, { type PageImageTarget } from './ExportPageImageDialog';
import PageList from './PageList';
import CommentsPanel from './CommentsPanel';
import RedactPanel from './RedactPanel';
import CommentEditor, { type AnnotationDraft } from './CommentEditor';
import { DrawingEditor, PenOptions, usePenTool } from './PenTool';
import TextBoxPanel from './TextBoxPanel';
import { TextBoxOptions, useTextBoxTool } from './TextBoxTool';
import FillSignPanel from './FillSignPanel';
import { FillSignOptions, useFillSignTool } from './FillSignTool';
import SignatureDialog from './SignatureDialog';
import { ShapeOptions, useShapeTool } from './ShapeTool';
import ShapeStylePanel from './ShapeStylePanel';
import RecoveryOfferDialog from './RecoveryOfferDialog';
import RecoveryBlockedBanner from './RecoveryBlockedBanner';
import NoCrashRecoveryStatus, { NoCrashRecoveryMark } from './NoCrashRecovery';
import { afterUpdate, withoutUnprotected, type UnprotectedDocs } from './recoveryUnprotected';
import { DISCARD_UNCONFIRMED_NOTICE, OWNER_UNLOCKED_NOTICE, showsQuarantineFolder, withoutCrashRecovery, NO_CRASH_RECOVERY, PARTLY_NO_CRASH_RECOVERY } from './recoveryNotices';
import { withoutBlocked } from './recoveryBlocked';
import type { TextHighlightSelection, TextHighlightSelectionSource } from './textHighlightSelection';
import { addMark, markCount, newRedactionDraft, outcomeNotice, redactionRequest, type RedactionDraft } from './redaction';
import { readPreferences, savePreferences, type FitMode } from './preferences';

import { readRecentFiles, saveRecentFiles, rememberFile } from './recentFiles';
import { useKeepFocus } from './keepFocus';
import { restoreModalFocus } from './modalFocus';
import { useHeldKeyGuard } from './heldKey';
import { typing, useWaitingFiles } from './useWaitingFiles';
import WaitingFilesNotice from './WaitingFilesNotice';
import { useMenuKeys } from './menuKeys';
import { autofillWarning, buildSummary, toolPlanned, toolWorks, workingSummary, workingTools } from './features';
import s from './Workspace.module.css';

const icons: Record<string, LucideIcon> = { 'Create a PDF': FilePlus2, 'Combine files': Combine, 'Compare files': FileDiff, 'Organize pages': LayoutGrid, 'Edit a PDF': FilePenLine, 'Export a PDF': FileOutput, 'Scan & OCR': ScanLine, 'Fill forms': FilePenLine, 'Fill & Sign': Signature, 'Protect a PDF': ShieldCheck, 'Redact a PDF': ShieldCheck, 'Comment': MessageSquare, 'Compress a PDF': ArrowDownToLine };
function IconButton({ icon: Icon, label, onClick, onPointerDown, disabled = false, active, penSurface = false, penClose = false, penSave = false }: { icon: LucideIcon; label: string; onClick?: () => void; onPointerDown?: () => void; disabled?: boolean; active?: boolean; penSurface?: boolean; penClose?: boolean; penSave?: boolean }) {
  return <button className={`${s.iconButton} ${active ? s.activeIcon : ''}`} aria-pressed={active} aria-label={label} title={disabled && !onClick ? `${label} — not implemented yet` : label} onPointerDown={onPointerDown} onClick={onClick} disabled={disabled} data-pen-surface={penSurface ? '' : undefined} data-pen-close={penClose ? '' : undefined} data-pen-saves={penSave ? '' : undefined}><Icon size={19} strokeWidth={1.7} /></button>;
}
/** What follows once the redaction panel is left: nothing, the Select tool or the Pan tool. */
type LeaveRedaction = 'close' | 'select' | 'pan';
const WAITING_WHEN_CLOSING = 'PDFs from Windows are still waiting. They will not be opened.';
const FINISH_BEFORE_CLOSING = 'Finish the current operation or dialog before closing.';
const MARKS_KEEP_OPEN = 'Unapplied redaction marks would be lost. Create the redacted copy, or press Esc to discard the marks, before closing.';
/** What closing would lose or interrupt. Closing the window, closing a tab and installing an update all ask `closeBlocker`. */
type CloseBlocker = 'locked' | 'live-drawing' | 'busy' | 'refused-drawing' | 'held-drawing' | 'refused-text' | 'held-text' | 'refused-fill' | 'held-fill' | 'marks' | 'sending' | 'edits';
const UPDATE_REFUSED: Record<CloseBlocker, string> = {
  locked: 'Close the recovery-locked PDF before updating.',
  'live-drawing': 'Finish or undo the drawing in progress before updating.',
  busy: 'Finish the current operation or dialog before updating.',
  sending: 'Finish the current operation or dialog before updating.',
  'refused-drawing': 'A drawing could not be saved. Finish or undo it before updating.',
  'held-drawing': 'Finish or undo the drawing in progress before updating.',
  'refused-text': 'A text box could not be added. Finish or discard it before updating.',
  'held-text': 'Finish or discard the text box in progress before updating.',
  'refused-fill': 'Some text could not be added. Finish or discard it before updating.',
  'held-fill': 'Finish or discard the text in progress before updating.',
  marks: 'Unapplied redaction marks would be lost. Create the redacted copy, or close Software updates and press Esc to discard the marks, before updating.',
  edits: 'Save a copy of every edited document or discard those edits before updating.',
};
type AnnotationsLoad = { request: string; annotations: DocumentAnnotations | null; error: string };
type FormsLoad = { request: string; fields: DocumentFormFields | null; error: string };
type PageLabelsLoad = { request: string; labels: DocumentPageLabels | null };

const DRAWING_CLOSE_REFUSED = 'Finish or undo the drawing in progress before closing.';
const TEXT_CLOSE_REFUSED = 'Finish or discard the text box in progress before closing.';
const TEXT_FIRST = 'Finish or discard the text box in progress first.';
const FILL_CLOSE_REFUSED = 'Finish or discard the text in progress before closing.';
const FILL_FIRST = 'Finish or discard the text in progress first.';
const MARKS_FIXED = 'What you added with Fill & Sign is part of the pages in the copy and cannot be moved or deleted there.';
/** What a saved copy would show differently from what the user may expect (SM7 A-11, A-12). */
const markWarnings = (notices: MarkNotice[]) => {
  const pages = (kind: MarkNotice['kind']) => [...new Set(notices.filter(notice => notice.kind === kind).map(notice => notice.page + 1))].sort((a, b) => a - b);
  const on = (list: number[]) => `page${list.length === 1 ? '' : 's'} ${list.join(', ')}`;
  const hidden = pages('hidden'), partly = pages('partlyHidden'), covered = pages('covered');
  return [
    hidden.length && `On ${on(hidden)}, something you added is outside the cropped area. It will not show, but it stays in the copy and other people can find it.`,
    partly.length && `On ${on(partly)}, something you added is partly outside the cropped area. The hidden part stays in the copy.`,
    covered.length && `On ${on(covered)}, something you added touches a form field or comment, which is drawn on top and may cover it.`,
  ].filter(Boolean).join(' ');
};
const annotationRequests = new Map<string, Promise<DocumentAnnotations>>();
const formRequests = new Map<string, Promise<DocumentFormFields>>();
function shareRequest<T>(requests: Map<string, Promise<T>>, key: string, start: () => Promise<T>): Promise<T> {
  const existing = requests.get(key);
  if (existing) return existing;
  const request = start();
  requests.set(key, request);
  void request.then(
    () => { if (requests.get(key) === request) requests.delete(key); },
    () => { if (requests.get(key) === request) requests.delete(key); },
  );
  return request;
}

// Every dialog here is a <dialog>, so one that the app state does not list is still found on screen.
const dialogOnScreen = (selector = 'dialog[open]') => !!globalThis.document?.querySelector?.(selector);

export default function App() {
  const [preferences] = useState(readPreferences);
  const [documents, setDocuments] = useState<DocumentInfo[]>([]);
  const [active, setActive] = useState<number | null>(null);
  const [view, setView] = useState<'home' | 'tools' | 'document'>('home');
  const [section, setSection] = useState('Recent');
  const [query, setQuery] = useState('');
  const [toolsOpen, setToolsOpen] = useState(preferences.toolsOpen);
  const [nav, setNav] = useState(preferences.nav);
  const [searchOpen, setSearchOpen] = useState(false);
  const [activeSearch, setActiveSearch] = useState<ActiveSearch | null>(null);
  const [bookmarksOpen, setBookmarksOpen] = useState(false);
  const [labelsOpen, setLabelsOpen] = useState(false);
  const [attachmentsOpen, setAttachmentsOpen] = useState(false);
  const [ownerUnlocks, setOwnerUnlocks] = useState(0);
  const [pageTextOpen, setPageTextOpen] = useState(false);
  const [pageOcrTarget, setPageOcrTarget] = useState<PageOcrTarget | null>(null);
  const unavailableOcr = (reason: string): OcrCapability => ({ available: false, reason, language: null, searchablePdfAvailable: false, searchablePdfReason: reason, searchablePdfDpi: null, searchablePdfMaxPages: 32, searchablePdfMaxPixels: 33_554_432, searchablePdfMaxWords: 100_000, searchablePdfMaxTextBytes: 8_388_608, searchablePdfCharacters: null });
  const [ocr, setOcr] = useState<OcrCapability>(() => unavailableOcr(native ? 'Checking OCR availability…' : 'OCR is unavailable in the browser preview.'));
  const [searchableOcrTarget, setSearchableOcrTarget] = useState<SearchableOcrTarget | null>(null);
  const [largeOcrRefresh, setLargeOcrRefresh] = useState(0);
  const [keepTarget, setKeepTarget] = useState<{ id: number; revision: number; name: string } | null>(null);
  const [keepRefresh, setKeepRefresh] = useState(0);
  const [printOpen, setPrintOpen] = useState(false);
  const [propertiesOpen, setPropertiesOpen] = useState(false);
  const [noticesOpen, setNoticesOpen] = useState(false);
  const [passwordRequest, setPasswordRequest] = useState<{ challenge: Extract<OpenResult, { status: 'password_required' }>; organize: boolean } | null>(null);
  const passwordBlocking = useRef(false);
  const dropOpening = useRef(false);
  useEffect(() => { if (searchOpen) setBookmarksOpen(false); }, [searchOpen]);
  useEffect(() => { if (searchOpen || bookmarksOpen || !nav) { setLabelsOpen(false); setAttachmentsOpen(false); } }, [searchOpen, bookmarksOpen, nav]);
  const [menu, setMenu] = useState(false);
  const [updatesOpen, setUpdatesOpen] = useState(false);
  const [dark, setDark] = useState(preferences.dark);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  // Kept apart from `error` so that it never replaces a recovery instruction.
  const [lostDrawing, setLostDrawing] = useState('');
  const [zoom, setZoom] = useState(preferences.zoom);
  const [fit, setFit] = useState<FitMode>(preferences.fit);
  const [hand, setHand] = useState(preferences.hand);
  const [page, setPage] = useState(0);
  const readingPages = useRef(new Map<number, number>());
  const [target, setTarget] = useState<{ page: number; token: number; destination?: BookmarkDestination | null }>({ page: 0, token: 0 });
  const [recentFiles, setRecentFiles] = useState(readRecentFiles);
  const historyNotCleared = useRef(false);
  const [organizing, setOrganizing] = useState(false);
  const [combineOpen, setCombineOpen] = useState(false);
  const [compareOpen, setCompareOpen] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  const [multiImageOpen, setMultiImageOpen] = useState(false);
  const [imageReplacementTarget,setImageReplacementTarget]=useState<ImageReplacementTarget|null>(null);
  const [textReplacementTarget,setTextReplacementTarget]=useState<TextReplacementTarget|null>(null);
  const newCopyModalOpen=multiImageOpen||imageReplacementTarget!==null||textReplacementTarget!==null;
  const [insertOpen, setInsertOpen] = useState(false);
  const [replaceOpen, setReplaceOpen] = useState(false);
  const [formsOpen, setFormsOpen] = useState(false);
  const [pageImageTarget, setPageImageTarget] = useState<PageImageTarget | null>(null);
  const [formsLoad, setFormsLoad] = useState<FormsLoad>({ request: '', fields: null, error: '' });
  const [replaceRange, setReplaceRange] = useState({ start: 0, count: 1 });
  const [commentsOpen, setCommentsOpen] = useState(false);
  const [commentMode, setCommentMode] = useState(false);
  const [highlightMode, setHighlightMode] = useState(false);
  const [penMode, setPenMode] = useState(false);
  const [shapeMode, setShapeMode] = useState(false);
  const [textMode, setTextMode] = useState(false);
  const [discardText, setDiscardText] = useState<number | 'window' | 'box' | null>(null);
  const [fillMode, setFillMode] = useState(false);
  const [discardFill, setDiscardFill] = useState<number | 'window' | 'text' | null>(null);
  const [markWarning, setMarkWarning] = useState<{ message: string; answer: (save: boolean) => void } | null>(null);
  const [redactionDraft, setRedactionDraft] = useState<RedactionDraft | null>(null);
  // Holds for the marks it was made from; any change to them makes it stale.
  const [redactionReview, setRedactionReview] = useState<{ marks: RedactionDraft['pages']; result: RedactionReview; textFailure: string } | null>(null);
  const currentReview = redactionDraft && redactionReview?.marks === redactionDraft.pages ? redactionReview : null;
  const markedAreas = redactionDraft ? markCount(redactionDraft) : 0;
  const [discardMarks, setDiscardMarks] = useState<LeaveRedaction | null>(null);
  const [annotationsLoad, setAnnotationsLoad] = useState<AnnotationsLoad>({ request: '', annotations: null, error: '' });
  const [pageLabelsLoad, setPageLabelsLoad] = useState<PageLabelsLoad>({ request: '', labels: null });
  const [commentEditor, setCommentEditor] = useState<AnnotationDraft | null>(null);
  const [textHighlightSelection, setTextHighlightSelection] = useState<TextHighlightSelection | null>(null);
  const retainedTextHighlightSelection = useRef<TextHighlightSelection | null>(null);
  const pointerTextHighlightSelection = useRef<TextHighlightSelection | null>(null);
  const [pendingClose, setPendingClose] = useState<number | 'window' | null>(null);
  const [closingWithFiles, setClosingWithFiles] = useState(false);
  const [recoveryOffer, setRecoveryOffer] = useState<{ document: DocumentInfo; offer: RecoveryOffer } | null>(null);
  const [recoveryChoiceError, setRecoveryChoiceError] = useState('');
  const [recoveryLocked, setRecoveryLocked] = useState<Set<number>>(() => new Set());
  const [recoveryBlockedDocs, setRecoveryBlockedDocs] = useState<Record<number, RecoveryBlocked>>({});
  const [unprotectedDocs, setUnprotectedDocs] = useState<UnprotectedDocs>({});
  const menuButton = useRef<HTMLButtonElement | null>(null);
  const menuKeys = useMenuKeys(menu, menuButton, () => setMenu(false));
  useHeldKeyGuard();
  const lastWorkspaceFocus = useRef<HTMLElement | null>(null);
  const modalReturnFocus = useRef<HTMLElement | null>(null);
  const modalWasOpen = useRef(false);
  const closingDocument = useRef<number | null>(null);
  const [discardDrawing, setDiscardDrawing] = useState<number | 'window' | null>(null);
  const [clearingHistory, setClearingHistory] = useState(false);
  const overlayEdits = useRef(new Map<number, number>());
  const windowDiscarding = useRef(false);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const modalBesidesUpdates = discardMarks !== null || recoveryLocked.size > 0 || recoveryOffer !== null || pageTextOpen || pageOcrTarget !== null || searchableOcrTarget !== null || keepTarget !== null || newCopyModalOpen || printOpen || propertiesOpen || noticesOpen || passwordRequest !== null || closingWithFiles || pendingClose !== null || discardDrawing !== null || discardText !== null || discardFill !== null || markWarning !== null || clearingHistory || createOpen || pageImageTarget !== null || combineOpen || insertOpen || replaceOpen || formsOpen || commentEditor !== null;
  const modalOpen = modalBesidesUpdates || updatesOpen;
  useLayoutEffect(() => {
    if (modalOpen && !modalWasOpen.current) {
      modalReturnFocus.current = lastWorkspaceFocus.current;
    } else if (!modalOpen && modalWasOpen.current) {
      restoreModalFocus(modalReturnFocus.current, menuButton.current);
      modalReturnFocus.current = null;
    }
    modalWasOpen.current = modalOpen;
  }, [modalOpen]);
  useEffect(() => {
    if (!savePreferences({ dark, zoom, fit, hand, toolsOpen, nav })) setNotice('Your reading preferences could not be saved. They will last for this session only.');
  }, [dark, zoom, fit, hand, toolsOpen, nav]);
  useEffect(() => {
    if (saveRecentFiles(recentFiles)) historyNotCleared.current = false;
    else setNotice(historyNotCleared.current ? 'The file history could not be cleared. The removed files will be listed again the next time the app opens.' : 'Recent files and stars could not be saved. They will last for this session only.');
  }, [recentFiles]);
  useEffect(() => {
    let disposed = false;
    if (!native) return;
    void getOcrCapability().then(capability => {
      const pageCoherent = capability?.available === true && capability.reason === null && capability.language === 'eng' || capability?.available === false && typeof capability.reason === 'string' && capability.reason.trim().length > 0 && capability.language === null;
      const searchableCoherent = typeof capability?.searchablePdfAvailable === 'boolean' && capability.searchablePdfMaxPages === 32 && capability.searchablePdfMaxPixels === 33_554_432 && capability.searchablePdfMaxWords === 100_000 && capability.searchablePdfMaxTextBytes === 8_388_608 && (capability.searchablePdfAvailable ? capability.searchablePdfReason === null && capability.searchablePdfDpi === 150 && capability.searchablePdfCharacters === 'Unicode words without control or whitespace characters' : typeof capability.searchablePdfReason === 'string' && capability.searchablePdfReason.trim().length > 0 && capability.searchablePdfDpi === null && capability.searchablePdfCharacters === null);
      const coherent = pageCoherent && searchableCoherent;
      if (!disposed && coherent) setOcr(capability);
      else if (!disposed) setOcr(unavailableOcr('OCR is unavailable in this build.'));
    }).catch(() => { if (!disposed) setOcr(unavailableOcr('OCR is unavailable in this build.')); });
    return () => { disposed = true; };
  }, []);
  const [starting, setStarting] = useState(native);
  const [startWait, setStartWait] = useState(false);
  useEffect(() => {
    if (!native) return;
    let disposed = false;
    void (async () => engineStarted())().catch(() => {}).then(() => { if (!disposed) setStarting(false); });
    return () => { disposed = true; };
  }, []);
  useEffect(() => {
    if (!busy || !starting) return;
    const timer = setTimeout(() => setStartWait(true), 1000);
    return () => { clearTimeout(timer); setStartWait(false); };
  }, [busy, starting]);
  const latest = useRef({ documents, busy, active, dialogOpen: false, dialogBesidesUpdates: false, recoveryLocked: false, unsavedMarks: false, drawing: null as 'held' | 'refused' | null, text: null as 'held' | 'refused' | null, fill: null as 'held' | 'refused' | null, liveDrawing: false });
  latest.current = {
    documents, busy, active, liveDrawing: false,
    dialogOpen: modalOpen,
    dialogBesidesUpdates: modalBesidesUpdates,
    recoveryLocked: recoveryLocked.size > 0,
    unsavedMarks: markedAreas > 0,
    drawing: null,
    text: null,
    fill: null,
  };
  /** Reads only refs, so that every caller sees the state at the moment it asks. With `tab`, only what closing that tab would lose. */
  const closeBlocker = (busyNow: boolean, dialogNow: boolean, tab?: number): CloseBlocker | null => {
    const now = latest.current;
    if (tab === undefined && now.recoveryLocked) return 'locked';
    // A shape or pen stroke still under the pointer; released strokes that wait or failed come below.
    if (now.liveDrawing) return 'live-drawing';
    if (busyNow || dialogNow || closingDocument.current !== null) return 'busy';
    if (tab === undefined ? now.drawing : pen.holds(tab)) return now.drawing === 'refused' ? 'refused-drawing' : 'held-drawing';
    if (tab === undefined ? now.text : texts.holds(tab)) return now.text === 'refused' ? 'refused-text' : 'held-text';
    if (tab === undefined ? now.fill : fill.holds(tab)) return now.fill === 'refused' ? 'refused-fill' : 'held-fill';
    if (now.unsavedMarks) return 'marks';
    if (tab === undefined ? overlayEdits.current.size : overlayEdits.current.has(tab)) return 'sending';
    return now.documents.some(document => document.dirty && (tab === undefined || document.id === tab)) ? 'edits' : null;
  };
  const waitingFromWindows = useRef<Pick<ReturnType<typeof useWaitingFiles>, 'waiting' | 'stop' | 'resume'>>({ waiting: () => false, stop: async () => true, resume: () => {} });
  /** Why an update cannot be installed now. `downloading` leaves out the busy state the update itself sets. */
  const updateBlocked = (downloading = false) => {
    const blocker = closeBlocker(!downloading && latest.current.busy, latest.current.dialogBesidesUpdates || dialogOnScreen('dialog[open]:not([aria-labelledby="updates-title"])'));
    if (!blocker && waitingFromWindows.current.waiting()) return 'PDFs from Windows are waiting. Let them open, or choose not to open them, before updating.';
    return blocker && UPDATE_REFUSED[blocker];
  };
  useEffect(() => {
    if (!native) return;
    const unlisten = getCurrentWindow().onCloseRequested(event => {
      const blocker = closeBlocker(latest.current.busy, latest.current.dialogOpen || dialogOnScreen());
      if (!blocker && !waitingFromWindows.current.waiting()) return waitingFromWindows.current.stop().then(stopped => { if (!stopped) { event.preventDefault(); setClosingWithFiles(true); } });
      event.preventDefault();
      if (!blocker) { setClosingWithFiles(true); return; }
      if (blocker === 'locked') setNotice('Close the recovery-locked PDF before closing the window.');
      else if (blocker === 'busy' || blocker === 'sending') setNotice(FINISH_BEFORE_CLOSING);
      else if (blocker === 'refused-drawing') setDiscardDrawing('window');
      else if (blocker === 'live-drawing' || blocker === 'held-drawing') setNotice(DRAWING_CLOSE_REFUSED);
      else if (blocker === 'refused-text') setDiscardText('window');
      else if (blocker === 'held-text') setNotice(TEXT_CLOSE_REFUSED);
      else if (blocker === 'refused-fill') setDiscardFill('window');
      else if (blocker === 'held-fill') setNotice(FILL_CLOSE_REFUSED);
      else if (blocker === 'marks') { setError(''); setNotice(MARKS_KEEP_OPEN); }
      else setPendingClose('window');
    });
    return () => { void unlisten.then(stop => stop()); };
  }, []);
  const doc = documents.find(d => d.id === active);
  useKeepFocus(busy, doc?.id, doc?.revision, () => shapes.refocusing() || texts.refocusing());
  // A Viewer that comes back, for example from Organize pages, starts at the page last read.
  const viewerShown = !!doc && view === 'document' && !organizing;
  const [viewerWasShown, setViewerWasShown] = useState(false);
  if (viewerShown !== viewerWasShown) {
    setViewerWasShown(viewerShown);
    if (viewerShown && target.page !== page) setTarget(value => ({ page, token: value.token + 1 }));
  }
  const lacksRecovery = (document: DocumentInfo) => document.id in unprotectedDocs || document.id in recoveryBlockedDocs || document.outside_recovery === 'only';
  const recoveryMark = (document: DocumentInfo) => lacksRecovery(document) ? NO_CRASH_RECOVERY : document.outside_recovery === 'also' ? PARTLY_NO_CRASH_RECOVERY : null;
  const onScreen = view === 'document' ? doc?.id : undefined;
  const receiveSearch = useCallback((search: ActiveSearch | null) => setActiveSearch(search), []);
  const closeSearch = useCallback(() => { setSearchOpen(false); setActiveSearch(null); }, []);
  useEffect(() => { setActiveSearch(null); }, [active, doc?.revision, organizing, searchOpen]);
  useEffect(() => { setCommentMode(false); setHighlightMode(false); setCommentsOpen(false); setCommentEditor(null); setFormsOpen(false); }, [active]);
  // With many tabs the strip scrolls: the tab that is shown is kept in sight.
  const tabStrip = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const show = () => tabStrip.current?.querySelector?.('[aria-current="page"]')?.parentElement?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    show();
    window.addEventListener?.('resize', show);
    return () => window.removeEventListener?.('resize', show);
  }, [active, view, documents.length]);
  useEffect(() => { setRedactionDraft(null); }, [active, doc?.revision]);
  useEffect(() => { retainedTextHighlightSelection.current = null; pointerTextHighlightSelection.current = null; setTextHighlightSelection(null); }, [active, doc?.revision, hand, commentMode, highlightMode]);
  const annotationsNeeded = commentMode || highlightMode || penMode || shapeMode || textMode || commentsOpen || commentEditor !== null || textHighlightSelection !== null;
  const annotationsRequest = doc ? `${doc.id}:${doc.revision}` : '';
  useEffect(() => {
    if (!doc || !annotationsNeeded) { setAnnotationsLoad({ request: '', annotations: null, error: '' }); return; }
    let disposed = false;
    setAnnotationsLoad({ request: annotationsRequest, annotations: null, error: '' });
    shareRequest(annotationRequests, annotationsRequest, () => documentAnnotations(doc.id, doc.revision)).then(value => {
      if (disposed || value.documentId !== doc.id || value.revision !== doc.revision) return;
      setAnnotationsLoad({ request: annotationsRequest, annotations: value, error: '' });
    }).catch(reason => { if (!disposed) setAnnotationsLoad({ request: annotationsRequest, annotations: null, error: String(reason) }); });
    return () => { disposed = true; };
  }, [annotationsNeeded, annotationsRequest, doc?.id, doc?.revision]);
  const annotations = annotationsLoad.request === annotationsRequest ? annotationsLoad.annotations : null;
  const pen = usePenTool({ doc, busy, annotations, active: penMode, setActive: setPenMode, otherToolActive: hand || commentMode || highlightMode || !!redactionDraft || organizing || view !== 'document', selecting: commentMode && !hand && !highlightMode && !redactionDraft, mutate: operation => mutateAnnotation(operation), report: setError, lost: setLostDrawing, locked: recoveryLocked, openDocuments: documents });
  const shapes = useShapeTool({ doc, busy, annotations, active: shapeMode, setActive: setShapeMode, otherToolActive: hand || commentMode || highlightMode || !!redactionDraft || organizing || view !== 'document', selecting: commentMode && !hand && !highlightMode && !redactionDraft, loadError: annotationsLoad.request === annotationsRequest ? annotationsLoad.error : '', mutate: operation => mutateAnnotation(operation), report: setError });
  const texts = useTextBoxTool({ doc, busy, annotations, active: textMode, setActive: setTextMode, otherToolActive: hand || commentMode || highlightMode || !!redactionDraft || organizing || view !== 'document', selecting: commentMode && !hand && !highlightMode && !redactionDraft, loadError: annotationsLoad.request === annotationsRequest ? annotationsLoad.error : '', mutate: operation => mutateAnnotation(operation), report: setError, notify: setNotice, lost: setLostDrawing, locked: recoveryLocked, openDocuments: documents });
  const fill = useFillSignTool({ doc, busy, active: fillMode, setActive: setFillMode, otherToolActive: hand || commentMode || highlightMode || !!redactionDraft || organizing || view !== 'document', mutate: operation => mutateAnnotation(operation), report: setError, lost: setLostDrawing, locked: recoveryLocked, openDocuments: documents });
  if (pen.selected || shapes.selected || texts.selected || fill.selected || fill.signing) latest.current.dialogOpen = latest.current.dialogBesidesUpdates = true;
  // A stroke or shape under the pointer only: held and failed pen drawings are handled below.
  if (pen.stroking || shapes.drawing || texts.dragging || fill.dragging) latest.current.dialogOpen = true;
  latest.current.liveDrawing = shapes.drawing || pen.stroking || texts.dragging || fill.dragging;
  latest.current.text = texts.unsaved;
  latest.current.fill = fill.unsaved;
  /** A box being typed is not in the document yet, so nothing that reads or leaves this document starts before it is. */
  const textInTheWay = () => { if (!doc || !texts.holds(doc.id) && !fill.holds(doc.id)) return false; setError(''); setNotice(texts.holds(doc.id) ? TEXT_FIRST : FILL_FIRST); return true; };
  latest.current.drawing = !pen.pending ? null : pen.failed ? 'refused' : 'held';
  useEffect(() => {
    if (notice !== FINISH_BEFORE_CLOSING) return;
    const clearWhenFree = () => {
      const now = latest.current;
      if (!now.busy && !now.dialogOpen && closingDocument.current === null && !overlayEdits.current.size && !dialogOnScreen()) setNotice('');
    };
    clearWhenFree();
    // Organize pages keeps its own dialogs, so closing one renders nothing here.
    if (typeof MutationObserver === 'undefined') return;
    const observer = new MutationObserver(clearWhenFree);
    observer.observe(document.body, { childList: true, subtree: true, attributeFilter: ['open'] });
    return () => observer.disconnect();
  });
  const formsRequest = doc ? `${doc.id}:${doc.revision}` : '';
  useEffect(() => {
    if (!doc || !formsOpen) { setFormsLoad({ request: '', fields: null, error: '' }); return; }
    let disposed = false;
    setFormsLoad({ request: formsRequest, fields: null, error: '' });
    shareRequest(formRequests, formsRequest, () => documentFormFields(doc.id, doc.revision)).then(value => {
      if (disposed || value.documentId !== doc.id || value.revision !== doc.revision) return;
      setFormsLoad({ request: formsRequest, fields: value, error: '' });
    }).catch(reason => { if (!disposed) setFormsLoad({ request: formsRequest, fields: null, error: String(reason) }); });
    return () => { disposed = true; };
  }, [doc?.id, doc?.revision, formsOpen, formsRequest]);
  const formFields = formsLoad.request === formsRequest ? formsLoad.fields : null;
  const pageLabelsRequest = doc ? `${doc.id}:${doc.revision}` : '';
  useEffect(() => {
    if (!doc || typeof documentPageLabels !== 'function') { setPageLabelsLoad({ request: '', labels: null }); return; }
    let disposed = false;
    const { id, revision, pages } = doc;
    setPageLabelsLoad({ request: pageLabelsRequest, labels: null });
    Promise.resolve().then(() => documentPageLabels(id, revision)).then(value => {
      if (disposed) return;
      const snapshot = validatePageLabels(value, pages.length);
      if (!snapshot || snapshot.documentId !== id || snapshot.revision !== revision) return;
      setPageLabelsLoad({ request: pageLabelsRequest, labels: snapshot });
    }).catch(() => {});
    return () => { disposed = true; };
  }, [doc?.id, doc?.revision, doc?.pages.length, pageLabelsRequest]);
  const pageLabels = pageLabelsLoad.request === pageLabelsRequest ? pageLabelsLoad.labels : null;
  // A viewing-only reason is about one PDF: it shows while that PDF is the chosen one.
  const viewOnlyReasons = useRef(new Map<number, string>());
  useEffect(() => {
    const reason = active === null ? undefined : viewOnlyReasons.current.get(active);
    setNotice(current => reason ?? ([...viewOnlyReasons.current.values()].includes(current) ? '' : current));
  }, [active]);
  const activate = (id: number) => {
    if (busy || recoveryOffer || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    const document = documents.find(item => item.id === id);
    if (!document) return;
    if ((texts.draft || fill.draft) && document.id !== active && textInTheWay()) return;
    if (pageOcrTarget && pageOcrTarget.id !== id) setPageOcrTarget(null);
    const next = clampPage(readingPages.current.get(id) ?? 0, document.pages.length);
    setActive(id); setView('document'); setPage(next); setTarget(value => ({ page: next, token: value.token + 1 }));
  };
  const showPage = (id: number, value: number) => { if (id === doc?.id) go(value); else if (documents.some(item => item.id === id)) { readingPages.current.set(id, value); activate(id); } };
  const trackPage = (value: number) => { if (doc) { const next = clampPage(value, doc.pages.length); readingPages.current.set(doc.id, next); setPage(next); } };
  const opened = (info: DocumentInfo, organize: boolean, initialPage = 0) => {
    const openedPage = clampPage(initialPage, info.pages.length);
    setDocuments(list => [...list, info]); setRecentFiles(list => rememberFile(list, info)); setOrganizing(organize);
    readingPages.current.set(info.id, openedPage);
    setActive(info.id); setView('document'); setPage(openedPage); setTarget(value => ({ page: openedPage, token: value.token + 1 }));
  };
  const acceptOpen = (result: OpenResult | null, organize: boolean) => {
    if (!mounted.current) {
      if (result?.status === 'opened') void closeDocument(result.document.id).catch(() => {});
      else if (result?.status === 'password_required') void cancelPasswordRequest(result.request_id).catch(() => {});
      return;
    }
    if (result?.status === 'opened') {
      const offer = result.recovery;
      const coherentOffer = !offer || result.document.revision === 0 && !result.document.dirty && Number.isSafeInteger(offer.revision) && offer.revision > 0 && Number.isSafeInteger(offer.currentPage) && offer.currentPage >= 0 && offer.currentPage < result.document.pages.length;
      if (!coherentOffer) { void closeDocument(result.document.id).catch(() => {}); setError('Recovery offered invalid state for this PDF.'); return; }
      // Recorded before the tab is chosen: choosing it is what shows the reason.
      if (result.view_only) viewOnlyReasons.current.set(result.document.id, result.view_only);
      opened(result.document, organize);
      const blocked = result.blocked;
      if (blocked) setRecoveryBlockedDocs(current => ({ ...current, [result.document.id]: blocked }));
      const { notice } = result;
      if (notice) setUnprotectedDocs(current => ({ ...current, [result.document.id]: { notice, revision: result.document.revision, until: 'journaled', edits: false } }));
      if (offer) { setRecoveryChoiceError(''); setRecoveryOffer({ document: result.document, offer }); }
    }
    else if (result?.status === 'password_required') { passwordBlocking.current = true; setPasswordRequest({ challenge: result, organize }); }
  };
  const open = useCallback(async (example = false, organize = false) => {
    if (busy || recoveryOffer || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    setBusy(true); setError(''); setMenu(false);
    try {
      acceptOpen(await openDocument(example), organize);
    } catch (e) { setError(String(e)); } finally { setBusy(false); }
  }, [busy, recoveryOffer, searchableOcrTarget, newCopyModalOpen]);
  const reopen = async (path: string) => {
    if (busy || recoveryOffer || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    if (markedAreas) { setNotice('Finish the current operation or dialog before opening another PDF.'); return; }
    const existing = documents.find(document => document.path === path);
    if (existing) { activate(existing.id); return; }
    setBusy(true); setError('');
    try {
      acceptOpen(await reopenDocument(path), false);
    } catch (e) { if (mounted.current) setError(/This path cannot be opened|Nothing was opened\./.test(String(e)) ?`Could not reopen this file. ${String(e)}` : `Could not reopen this file. It may have moved or been deleted. ${String(e)}`); }
    finally { if (mounted.current) setBusy(false); }
  };
  const recoveryBlocked = busy || recoveryOffer !== null || redactionDraft !== null || searchableOcrTarget !== null || newCopyModalOpen || updatesOpen || pageTextOpen || pageOcrTarget !== null || printOpen || propertiesOpen || noticesOpen || passwordRequest !== null || pendingClose !== null || createOpen || pageImageTarget !== null || combineOpen || insertOpen || replaceOpen || formsOpen || commentEditor !== null || closingDocument.current !== null;
  const chooseRecovery = async (keep: boolean) => {
    const pending = recoveryOffer;
    if (!pending || busy) return;
    setBusy(true); setError(''); setNotice(''); setRecoveryChoiceError('');
    try {
      if (keep) {
        const result = await keepRecoveredEdits(pending.document.id, pending.document.revision);
        if (!mounted.current) return;
        const coherent = result.document.id === pending.document.id && result.document.dirty === true && result.document.revision === pending.offer.revision && result.currentPage === pending.offer.currentPage && result.currentPage >= 0 && result.currentPage < result.document.pages.length;
        if (!coherent) throw new Error('Recovered edits did not match the offered document revision.');
        setDocuments(list => list.map(document => document.id === result.document.id ? result.document : document));
        readingPages.current.set(result.document.id, result.currentPage); setPage(result.currentPage); setTarget(value => ({ page: result.currentPage, token: value.token + 1 }));
        setNotice('Recovered edits are open. The source PDF was not changed.');
      } else {
        const result = await openOriginal(pending.document.id, pending.document.revision);
        if (!mounted.current) return;
        if (result.id !== pending.document.id || result.revision !== pending.document.revision || result.dirty || result.pages.length !== pending.document.pages.length) throw new Error('Open original did not return the unchanged source session.');
        setDocuments(list => list.map(document => document.id === result.id ? result : document));
        setNotice('Opened the original PDF and marked the offered recovery edits as discarded.');
      }
      setRecoveryOffer(null);
    } catch (reason) {
      if (!await handleCommittedRecoveryFailure(pending.document.id, pending.document.revision, reason) && mounted.current) setRecoveryChoiceError(String(reason));
    }
    finally { if (mounted.current) setBusy(false); }
  };
  const checkpoint = async () => {
    if (!doc?.dirty || recoveryBlocked) return;
    const captured = { id: doc.id, revision: doc.revision, currentPage: clampPage(page, doc.pages.length) };
    setBusy(true); setError(''); setNotice(''); setMenu(false);
    try {
      const receipt = await checkpointRecovery(captured.id, captured.revision, captured.currentPage);
      if (receipt.documentId !== captured.id || receipt.revision !== captured.revision || receipt.currentPage !== captured.currentPage) throw new Error('Recovery checkpoint acknowledgement did not match this document revision.');
      if (mounted.current) setUnprotectedDocs(current => withoutUnprotected(current, [captured.id]));
      if (mounted.current) setNotice('Recovery point saved for this revision. Recovery is manual, not automatic; full power-loss durability is not proven.');
    } catch (e) {
      if (!await handleCommittedRecoveryFailure(captured.id, captured.revision, e) && mounted.current) setError(String(e));
    } finally { if (mounted.current) setBusy(false); }
  };
  const restore = async () => {
    if (recoveryBlocked) return;
    setBusy(true); setError(''); setNotice(''); setMenu(false);
    try {
      const result = await restoreRecovery();
      if (!result) return;
      const coherent = Number.isSafeInteger(result.document?.id) && result.document.id > 0 && result.document.dirty === true && Array.isArray(result.document.pages) && result.document.pages.length > 0 && Number.isInteger(result.currentPage) && result.currentPage >= 0 && result.currentPage < result.document.pages.length;
      if (!coherent || !mounted.current) {
        if (Number.isSafeInteger(result.document?.id) && result.document.id > 0) void closeDocument(result.document.id).catch(() => {});
        if (!mounted.current) return;
        throw new Error('Recovery returned an invalid edited document.');
      }
      opened(result.document, false, result.currentPage);
      setNotice('Recovered unsaved edits from the selected source PDF. The source file was not changed.');
    } catch (e) { if (mounted.current) setError(String(e)); } finally { if (mounted.current) setBusy(false); }
  };
  const setAside = async (id: number) => {
    if (busy) return;
    setBusy(true); setError(''); setNotice('');
    try {
      const unblocked = await setAsideRecovery(id);
      if (!mounted.current) return;
      setRecoveryBlockedDocs(current => withoutBlocked(current, unblocked));
      setNotice('The crash-recovery data was moved to the quarantine folder. It was not deleted.');
    } catch (reason) { if (mounted.current) setError(String(reason)); }
    finally { if (mounted.current) setBusy(false); }
  };
  const revealQuarantine = () => { void showQuarantineFolder().catch(reason => { if (mounted.current) setError(String(reason)); }); };
  async function handleCommittedRecoveryFailure(id: number, revision: number, reason: unknown): Promise<boolean> {
    if (!recoveryCommittedReopenRequired(reason, id, revision)) return false;
    setRecoveryLocked(current => new Set(current).add(id));
    try {
      await closeDocument(id);
      readingPages.current.delete(id); setDocuments(list => list.filter(document => document.id !== id));
      setRecoveryBlockedDocs(current => withoutBlocked(current, [id])); setUnprotectedDocs(current => withoutUnprotected(current, [id]));
      setRecoveryLocked(current => { const next = new Set(current); next.delete(id); return next; });
      if (latest.current.active === id) { setActive(null); setView('home'); }
      setRecoveryOffer(current => current?.document.id === id ? null : current);
      setError('The edit may be saved in recovery, but its final confirmation failed. Reopen this PDF and choose Keep recovered edits or Open original.');
    } catch (closeReason) {
      setError(`The edit may be saved in recovery, but its final confirmation failed and the locked PDF could not close. Retry closing this tab before continuing. ${String(closeReason)}`);
    }
    return true;
  }
  // For tabs that stay open although their recovery data was discarded.
  const recreateRecovery = async (list: { id: number; revision: number; name: string }[]) => {
    for (const { id, revision, name } of list) {
      let kept = false;
      try { await checkpointRecovery(id, revision, readingPages.current.get(id) ?? 0); kept = true; } catch { }
      if (!mounted.current) continue;
      setUnprotectedDocs(current => kept ? withoutUnprotected(current, [id]) : current[id]?.until === 'closed' ? current : { ...current, [id]: { notice: withoutCrashRecovery([name]), revision, until: 'journaled', edits: true } });
    }
  };
  const close = async (id: number, discard = false) => {
    const locked = recoveryLocked.has(id);
    const dialog = !!recoveryOffer && (!locked || recoveryOffer.document.id !== id) || !!redactionDraft && (locked || !markedAreas) || !!searchableOcrTarget || newCopyModalOpen;
    // A recovery-locked tab takes no more edits, so only a running operation holds it.
    const blocker = !locked ? closeBlocker(busy, dialog, id) : busy || dialog || closingDocument.current !== null ? 'busy' : null;
    if (blocker && !(blocker === 'edits' && discard)) {
      if (blocker === 'live-drawing') setNotice(DRAWING_CLOSE_REFUSED);
      else if (blocker === 'refused-drawing' || blocker === 'held-drawing') setDiscardDrawing(id);
      else if (blocker === 'refused-text' || blocker === 'held-text') setDiscardText(id);
      else if (blocker === 'refused-fill' || blocker === 'held-fill') setDiscardFill(id);
      else if (blocker === 'marks') { setError(''); setNotice(MARKS_KEEP_OPEN); }
      else if (blocker === 'sending') setNotice(FINISH_BEFORE_CLOSING);
      else if (blocker === 'edits') setPendingClose(id);
      return;
    }
    if (pageOcrTarget?.id === id) setPageOcrTarget(null);
    closingDocument.current = id; setBusy(true); setError('');
    let discarded: DocumentInfo | null = null;
    try {
      if (discard) {
        const current = documents.find(document => document.id === id);
        if (!current?.dirty) throw new Error('The document changed before its recovery edits could be discarded.');
        const receipt = await discardRecovery(current.id, current.revision);
        discarded = current;
        if (receipt.documentId !== current.id || receipt.revision !== current.revision) throw new Error('Recovery discard acknowledgement did not match this document revision.');
      }
      await closeDocument(id); readingPages.current.delete(id); setDocuments(list => list.filter(d => d.id !== id));
      setRecoveryBlockedDocs(current => withoutBlocked(current, [id])); setUnprotectedDocs(current => withoutUnprotected(current, [id]));
      if (locked) {
        setRecoveryLocked(current => { const next = new Set(current); next.delete(id); return next; });
        setRecoveryOffer(current => current?.document.id === id ? null : current);
        setError('The edit may be saved in recovery, but its final confirmation failed. Reopen this PDF and choose Keep recovered edits or Open original.');
      }
      if (latest.current.active === id) { setActive(null); setView('home'); }
    } catch (e) {
      const revision = documents.find(document => document.id === id)?.revision;
      if (revision === undefined || !await handleCommittedRecoveryFailure(id, revision, e)) { if (discarded) await recreateRecovery([discarded]); setError(String(e)); }
    }
    finally { closingDocument.current = null; setBusy(false); }
  };
  /** Asks again when a file came in the meantime. */
  const closeWindow = async () => {
    if (!await waitingFromWindows.current.stop()) { setClosingWithFiles(true); return; }
    setClosingWithFiles(false);
    try { await getCurrentWindow().destroy(); } catch (reason) { waitingFromWindows.current.resume(); setError(String(reason)); }
  };
  const discardAndCloseWindow = async () => {
    if (busy || closingDocument.current !== null || windowDiscarding.current) return;
    windowDiscarding.current = true;
    // Before anything is discarded: a file that came just now is asked about first.
    if (!await waitingFromWindows.current.stop()) { windowDiscarding.current = false; return; }
    const dirty = documents.filter(document => document.dirty).map(document => ({ id: document.id, revision: document.revision, name: document.name }));
    const discarded: typeof dirty = [];
    let currentId: number | null = null;
    setPendingClose(null); setBusy(true); setError(''); setNotice('');
    try {
      for (const document of dirty) {
        currentId = document.id;
        const receipt = await discardRecovery(document.id, document.revision);
        discarded.push(document);
        if (receipt.documentId !== document.id || receipt.revision !== document.revision) throw new Error('Recovery discard acknowledgement did not match this document revision.');
      }
      await getCurrentWindow().destroy();
    } catch (reason) {
      windowDiscarding.current = false;
      waitingFromWindows.current.resume();
      const current = dirty.find(document => document.id === currentId);
      const unconfirmed = current !== undefined && recoveryCommittedReopenRequired(reason, current.id, current.revision);
      await recreateRecovery(unconfirmed ? [...discarded, current] : discarded);
      if (mounted.current) setError(unconfirmed ? DISCARD_UNCONFIRMED_NOTICE : String(reason));
      if (mounted.current) setBusy(false);
    }
  };
  const confirmDiscardDrawing = () => {
    const target = discardDrawing;
    if (target === null) return;
    setDiscardDrawing(null);
    pen.discard(target === 'window' ? undefined : target);
    if (target !== 'window') void close(target);
    else if (texts.holds()) setNotice(TEXT_CLOSE_REFUSED);
    else if (fill.holds()) setNotice(FILL_CLOSE_REFUSED);
    // Asked for on their own: the question about edits does not mention marks.
    else if (markedAreas) { setError(''); setNotice(MARKS_KEEP_OPEN); }
    else if (documents.some(document => document.dirty)) setPendingClose('window');
    else if (waitingFromWindows.current.waiting()) setClosingWithFiles(true);
    else if (!overlayEdits.current.size) void closeWindow();
  };
  const confirmDiscardText = () => {
    const target = discardText;
    if (target === null) return;
    setDiscardText(null);
    texts.discard(typeof target === 'number' ? target : undefined);
    if (target === 'box') return;
    if (target !== 'window') void close(target);
    else if (pen.holds()) setNotice(DRAWING_CLOSE_REFUSED);
    else if (fill.holds()) setNotice(FILL_CLOSE_REFUSED);
    else if (markedAreas) { setError(''); setNotice(MARKS_KEEP_OPEN); }
    else if (documents.some(document => document.dirty)) setPendingClose('window');
    else if (waitingFromWindows.current.waiting()) setClosingWithFiles(true);
    else if (!overlayEdits.current.size) void closeWindow();
  };
  const confirmDiscardFill = () => {
    const target = discardFill;
    if (target === null) return;
    setDiscardFill(null);
    fill.discard(typeof target === 'number' ? target : undefined);
    if (target === 'text') return;
    if (target !== 'window') void close(target);
    else if (pen.holds()) setNotice(DRAWING_CLOSE_REFUSED);
    else if (texts.holds()) setNotice(TEXT_CLOSE_REFUSED);
    else if (markedAreas) { setError(''); setNotice(MARKS_KEEP_OPEN); }
    else if (documents.some(document => document.dirty)) setPendingClose('window');
    else if (waitingFromWindows.current.waiting()) setClosingWithFiles(true);
    else if (!overlayEdits.current.size) void closeWindow();
  };
  const trackOverlayEdit = (id: number) => (sending: boolean) => {
    setBusy(sending);
    const count = (overlayEdits.current.get(id) ?? 0) + (sending ? 1 : -1);
    if (count > 0) overlayEdits.current.set(id, count); else overlayEdits.current.delete(id);
  };
  // A bookmark or label reply can arrive after its panel closed, and a save reply after a later edit: an older one is ignored.
  const updateDocument = (info: DocumentInfo) => {
    const shown = latest.current.documents.find(document => document.id === info.id);
    if (shown && olderReply(info, shown)) return;
    const pageCount = shown?.pages.length;
    setUnprotectedDocs(current => afterUpdate(current, info));
    setDocuments(list => list.map(document => document.id === info.id && !olderReply(info, document) ? info : document));
    // With the same number of pages the Viewer keeps its own place. Otherwise it goes to the page with the same number.
    if (pageCount === info.pages.length) return;
    const next = clampPage(readingPages.current.get(info.id) ?? 0, info.pages.length); readingPages.current.set(info.id, next);
    if (latest.current.active === info.id) { setPage(next); setTarget(value => ({ page: next, token: value.token + 1 })); }
  };
  const overlayFailure = (id: number) => (revision: number, reason: unknown) => handleCommittedRecoveryFailure(id, revision, reason);
  // An edit raises the revision, which would end these.
  const overlaysBlocked = busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen;
  const edit = async (action: PageEdit): Promise<boolean> => {
    if (!doc || busy || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return false;
    setBusy(true); setError(''); setNotice('');
    try { updateDocument(await editPages(doc.id, doc.revision, action, clampPage(page, doc.pages.length))); return true; }
    catch (e) { if (!await handleCommittedRecoveryFailure(doc.id, doc.revision, e)) setError(String(e)); return false; } finally { setBusy(false); }
  };
  /** Asks before a copy is made in which something added is hidden or covered. `marked` says whether it holds any. */
  const checkedMarks = async (document: DocumentInfo, pages?: number[]): Promise<{ save: boolean; marked: boolean }> => {
    const { marked, message } = await marksIn(document, page => !pages || pages.includes(page));
    return { save: await saveAnyway(message), marked };
  };
  const marksIn = async (document: DocumentInfo, within: (page: number) => boolean): Promise<{ marked: boolean; message: string }> => {
    if (!document.dirty) return { marked: false, message: '' };
    const marked = (await documentMarks(document.id, document.revision, false)).marks.some(mark => within(mark.page));
    return { marked, message: marked ? markWarnings((await checkMarks(document.id, document.revision)).notices.filter(notice => within(notice.page))) : '' };
  };
  const saveAnyway = async (message: string): Promise<boolean> => !message || await new Promise<boolean>(answer => setMarkWarning({ message, answer: save => { setMarkWarning(null); answer(save); } }));
  /**
   * The same question for a file made from two PDFs, with what would be left out of it. `replaced` is the range of
   * the first that does not go into it. Null when the person cancels; `notes` are told once the file is saved.
   */
  const checkedSources = async (first: DocumentInfo, second: DocumentInfo, replaced: [number, number] | null = null): Promise<{ accepted: AcceptedLosses; notes: string } | null> => {
    const inNewFile = (page: number) => !replaced || page < replaced[0] || page >= replaced[0] + replaced[1];
    // A source that cannot be listed is refused by the command itself, which also refuses a list not agreed to.
    const listed = await Promise.resolve().then(() => copyLosses(first, second, replaced)).catch(() => null);
    const losses = listed ?? [{ question: [], note: [] }, { question: [], note: [] }];
    const names = first.name === second.name ? ['First file', 'Second file'] : [first.name, second.name];
    const messages: string[] = [];
    for (const [index, document, within] of [[0, first, inNewFile], [1, second, () => true]] as const) {
      const { message } = await marksIn(document, within);
      if (message) messages.push(`${names[index]}: ${message}`);
      if (losses[index].question.length) messages.push(`${names[index]}: ${losses[index].question.join(' ')}`);
    }
    if (!await saveAnyway(messages.join(' '))) return null;
    const notes = losses.flatMap((loss, index) => loss.note.length ? [`${names[index]}: ${loss.note.join(' ')}`] : []).join(' ');
    return { accepted: [losses[0].question, losses[1].question], notes };
  };
  const tell = (notes: string) => { if (notes) setNotice(current => current ? `${current} ${notes}` : notes); };
  const save = async (pages?: number[]) => {
    if (!doc || busy || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    if (textInTheWay()) return;
    setBusy(true); setError(''); setNotice('');
    try {
      const marks = await checkedMarks(doc, pages);
      if (!marks.save) return;
      const result = await saveCopy(doc.id, doc.revision, pages);
      if (result) { updateDocument(result.document); setNotice(`Saved ${pages ? 'selected pages' : 'a copy'} to ${result.path}${pen.holds(doc.id) ? '. The drawing that has not been saved is not in it.' : ''}${marks.marked ? `. ${MARKS_FIXED}` : ''}`); }
    } catch (e) { setError(String(e)); } finally { setBusy(false); }
  };
  const split = async (pagesPerFile: number): Promise<SplitOutput | null> => {
    if (!doc || busy || closingDocument.current !== null || textInTheWay()) return null;
    setBusy(true); setError(''); setNotice('');
    try { return (await checkedMarks(doc)).save ? await splitDocument(doc.id, doc.revision, pagesPerFile) : null; }
    finally { setBusy(false); }
  };
  const crop = async (target: { id: number; revision: number; pages: number[] }, insets: CropInsets): Promise<void> => {
    if (!doc || doc.id !== target.id || busy || closingDocument.current !== null) throw new Error('The document is no longer ready to crop.');
    setBusy(true); setError(''); setNotice('');
    try { updateDocument(await cropPages(target.id, target.revision, target.pages, insets, clampPage(page, doc.pages.length))); }
    catch (reason) { if (!await handleCommittedRecoveryFailure(target.id, target.revision, reason)) throw reason; }
    finally { setBusy(false); }
  };
  const fromWindows = useWaitingFiles({
    enabled: native,
    ready: !starting,
    blocked: () => {
      // All that stops the window from closing, except edits that are safe in their own tab.
      const blocker = closeBlocker(latest.current.busy, latest.current.dialogOpen || dialogOnScreen());
      // A drop and a password are also covered by the busy state and the open dialog; asking twice does no harm.
      return blocker !== null && blocker !== 'edits' || dropOpening.current || passwordBlocking.current || redactionDraft !== null || typing();
    },
    show: id => { if (!documents.some(document => document.id === id)) return false; activate(id); return true; },
    accept: result => acceptOpen(result, false),
    // An error that is on screen stays: the user may not have read it.
    setBusy: value => { if (mounted.current) setBusy(value); },
  });
  waitingFromWindows.current = fromWindows;
  const reopenRef = useRef(reopen);
  reopenRef.current = reopen;
  useEffect(() => {
    if (!native) return;
    let disposed = false;
    let stop: (() => void) | null = null;
    const window = getCurrentWindow();
    if (typeof window.onDragDropEvent !== 'function') return;
    void window.onDragDropEvent(event => {
      if (disposed || event.payload.type !== 'drop') return;
      const paths = event.payload.paths;
      if (dropOpening.current || passwordBlocking.current || latest.current.busy || closingDocument.current !== null || latest.current.dialogOpen || latest.current.drawing || latest.current.text || latest.current.fill || latest.current.unsavedMarks || dialogOnScreen()) {
        setNotice('Finish the current operation or dialog before opening a dropped PDF.');
        return;
      }
      if (paths.length !== 1 || !paths[0] || paths[0].trim().length === 0) {
        setError('Drop exactly one PDF file at a time.');
        return;
      }
      const path = paths[0];
      if (!path.toLowerCase().endsWith('.pdf')) {
        setError('Drop a PDF file to open it.');
        return;
      }
      dropOpening.current = true;
      void reopenRef.current(path).finally(() => { dropOpening.current = false; });
    }).then(unlisten => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch(() => {});
    return () => { disposed = true; stop?.(); };
  }, []);
  useEffect(() => {
    if (pageOcrTarget && !documents.some(document => document.id === pageOcrTarget.id && document.revision === pageOcrTarget.revision)) setPageOcrTarget(null);
  }, [documents, pageOcrTarget]);
  const resetCrop = async (target: { id: number; revision: number; pages: number[] }): Promise<void> => {
    if (!doc || doc.id !== target.id || doc.revision !== target.revision || busy || closingDocument.current !== null) { setError('The document changed. Reset crop again.'); return; }
    setBusy(true); setError(''); setNotice('');
    try {
      const result = await resetCrops(target.id, target.revision, target.pages, clampPage(page, doc.pages.length));
      if (result.id !== target.id || !Number.isSafeInteger(result.revision) || (result.revision !== target.revision && result.revision !== target.revision + 1)) throw new Error('The crop reset returned an unexpected document.');
      if (result.revision === target.revision) setNotice('The selected pages have no crop edits from this session.');
      else updateDocument(result);
    } catch (reason) { if (!await handleCommittedRecoveryFailure(target.id, target.revision, reason)) setError(String(reason)); }
    finally { setBusy(false); }
  };
  const mutateAnnotation = async (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => {
    const current = doc;
    if (!current || busy || closingDocument.current !== null) throw new Error('The document is no longer ready for comments.');
    const latestDocument = latest.current.documents.find(document => document.id === current.id);
    if (!latestDocument || latestDocument.revision !== current.revision) throw new Error('The document changed. Reload its comments and try again.');
    setBusy(true); setError(''); setNotice('');
    try { updateDocument(await operation(current, clampPage(page, current.pages.length))); }
    catch (reason) { if (!await handleCommittedRecoveryFailure(current.id, current.revision, reason)) throw reason; }
    finally { setBusy(false); }
  };
  const receiveTextHighlightSelection = useCallback((selection: TextHighlightSelection | null, source: TextHighlightSelectionSource) => {
    if (!selection || !doc || busy || hand || commentMode || highlightMode || selection.id !== doc.id || selection.revision !== doc.revision || selection.page < 0 || selection.page >= doc.pages.length || selection.start < 0 || selection.end <= selection.start) {
      setTextHighlightSelection(current => current?.id === source.id && current.page === source.page && current.revision === source.revision ? null : current);
      if (retainedTextHighlightSelection.current?.id === source.id && retainedTextHighlightSelection.current.page === source.page && retainedTextHighlightSelection.current.revision === source.revision) retainedTextHighlightSelection.current = null;
      return;
    }
    pointerTextHighlightSelection.current = null;
    retainedTextHighlightSelection.current = selection;
    setTextHighlightSelection(selection);
  }, [busy, commentMode, doc, hand, highlightMode]);
  const captureTextHighlightSelection = () => { pointerTextHighlightSelection.current = retainedTextHighlightSelection.current; };
  const beginTextHighlight = () => {
    const selection = pointerTextHighlightSelection.current || retainedTextHighlightSelection.current;
    pointerTextHighlightSelection.current = null;
    if (!doc || busy || newCopyModalOpen || hand || commentMode || highlightMode || annotations?.status !== 'supported' || !selection || selection.id !== doc.id || selection.revision !== doc.revision || selection.page < 0 || selection.page >= doc.pages.length || !Number.isSafeInteger(selection.start) || !Number.isSafeInteger(selection.end) || selection.start < 0 || selection.end <= selection.start) return;
    retainedTextHighlightSelection.current = null;
    setTextHighlightSelection(null);
    setCommentsOpen(true);
    setCommentEditor({ kind: 'create-text-highlight', page: selection.page, start: selection.start, end: selection.end });
  };
  const beginComment = (commentPage: number, rect: CommentRect) => {
    if (!doc || busy || newCopyModalOpen || annotations?.status !== 'supported') return;
    setHighlightMode(false); setCommentsOpen(true); setCommentEditor({ kind: 'create', type: 'note', page: commentPage, rect });
  };
  const beginHighlight = (highlightPage: number, rect: CommentRect) => {
    if (!doc || busy || newCopyModalOpen || annotations?.status !== 'supported') return;
    setCommentMode(false); setCommentsOpen(true); setCommentEditor({ kind: 'create', type: 'area-highlight', page: highlightPage, rect });
  };
  const selectAnnotation = (annotation: Annotation) => {
    if (!doc || busy || newCopyModalOpen) return;
    go(annotation.page); setCommentsOpen(true); setCommentEditor({ kind: 'edit', annotation });
  };
  const addCommentOnCurrentPage = () => {
    if (!doc || busy || newCopyModalOpen || annotations?.status !== 'supported') return;
    setHand(false); setHighlightMode(false); setCommentMode(true); setCommentsOpen(false);
  };
  const addHighlightOnCurrentPage = () => {
    if (!doc || busy || newCopyModalOpen || annotations?.status !== 'supported') return;
    setHand(false); setCommentMode(false); setHighlightMode(true); setCommentsOpen(false);
  };
  const launchComments = () => {
    if (!doc || busy || redactionDraft || newCopyModalOpen || closingDocument.current !== null) return;
    closeSearch(); setBookmarksOpen(false); setOrganizing(false); setView('document'); setCommentsOpen(true);
  };
  const launchCommentMode = () => {
    if (redactionDraft || newCopyModalOpen) return;
    launchComments(); setHand(false); setHighlightMode(false); setCommentMode(true);
  };
  const launchHighlightMode = () => {
    if (redactionDraft || newCopyModalOpen) return;
    launchComments(); setHand(false); setCommentMode(false); setHighlightMode(true);
  };
  const launchPen = () => {
    if (penMode) { setPenMode(false); return; }
    if (!doc || busy || redactionDraft || newCopyModalOpen) return;
    setOrganizing(false); setView('document'); setHand(false); setCommentMode(false); setHighlightMode(false); setShapeMode(false); setTextMode(false); setFillMode(false); setPenMode(true);
  };
  const launchShapes = () => {
    if (shapeMode) { setShapeMode(false); return; }
    if (!doc || busy || redactionDraft || newCopyModalOpen) return;
    setOrganizing(false); setView('document'); setHand(false); setCommentMode(false); setHighlightMode(false); setPenMode(false); setTextMode(false); setFillMode(false); setShapeMode(true);
  };
  const launchTextBox = () => {
    if (textMode) { setTextMode(false); return; }
    if (!doc || busy || redactionDraft || newCopyModalOpen) return;
    setOrganizing(false); setView('document'); setHand(false); setCommentMode(false); setHighlightMode(false); setPenMode(false); setShapeMode(false); setFillMode(false); setTextMode(true);
  };
  const launchFillSign = () => {
    if (fillMode) { setFillMode(false); return; }
    if (!doc || busy || redactionDraft || newCopyModalOpen) return;
    setOrganizing(false); setView('document'); setHand(false); setCommentMode(false); setHighlightMode(false); setPenMode(false); setShapeMode(false); setTextMode(false); setFillMode(true);
  };
  const launchRedaction = () => {
    if (!doc || busy || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    if (textInTheWay()) return;
    retainedTextHighlightSelection.current=null; pointerTextHighlightSelection.current=null; setTextHighlightSelection(null);
    setMenu(false); setOrganizing(false); setView('document'); closeSearch(); setBookmarksOpen(false); setCommentsOpen(false); setCompareOpen(false); setCommentEditor(null); setCommentMode(false); setHighlightMode(false); setHand(false);
    setRedactionDraft(newRedactionDraft(doc));
  };
  const leaveRedaction = (next: LeaveRedaction, discard = false) => {
    if (redactionDraft && busy) return;
    if (markedAreas && !discard) { setDiscardMarks(next); return; }
    setDiscardMarks(null); setRedactionDraft(null);
    if (next === 'close') return;
    setHand(next === 'pan'); setCommentMode(false); setHighlightMode(false);
    if (next === 'select') { setPenMode(false); setShapeMode(false); setTextMode(false); setFillMode(false); }
  };
  const addRedaction = (redactionPage: number, rect: RasterRedactionRect) => {
    if (!busy) setRedactionDraft(draft => addMark(draft, doc, redactionPage, rect));
  };
  const reviewMarks = async () => {
    const draft = redactionDraft;
    if (!draft || !doc || busy || closingDocument.current !== null || draft.id !== doc.id || draft.revision !== doc.revision) { setError('The document changed. Start redaction again.'); return; }
    setBusy(true); setError(''); setNotice('');
    try { setRedactionReview({ marks: draft.pages, result: await reviewRedaction(redactionRequest(draft)), textFailure: '' }); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  };
  const applyRedaction = async (searchable: number[] | null) => {
    const draft = redactionDraft, review = currentReview;
    if (!review) return;
    if (!draft || !doc || busy || closingDocument.current !== null || draft.id !== doc.id || draft.revision !== doc.revision) { setError('The document changed. Start redaction again.'); return; }
    setBusy(true); setError(''); setNotice('');
    try {
      setRedactionReview({ ...review, textFailure: '' });
      const result = await redactDocument({ ...redactionRequest(draft), reviewed: review.result.edges, searchable });
      if (result?.kind === 'textFailed') setRedactionReview({ ...review, textFailure: result.reason });
      else if (result) { setRedactionDraft(null); setRedactionReview(null); opened(result.saved.document, false); setNotice(outcomeNotice(result, searchable !== null)); }
    } catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  };
  const combine = async (first: { id: number; revision: number }, second: { id: number; revision: number }): Promise<SavedCopy | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to combine PDFs.');
    if (first.id === second.id) throw new Error('Choose two different open PDFs.');
    const firstDocument = documents.find(document => document.id === first.id);
    const secondDocument = documents.find(document => document.id === second.id);
    if (!firstDocument || !secondDocument) throw new Error('One selected PDF is no longer open. Choose two open PDFs.');
    if (firstDocument.revision !== first.revision || secondDocument.revision !== second.revision) throw new Error('A selected PDF changed. Choose the order again.');
    if (firstDocument.pages.length + secondDocument.pages.length > 4096) throw new Error('These PDFs exceed the 4,096-page combine limit.');
    setBusy(true); setError(''); setNotice('');
    try {
      const checked = await checkedSources(firstDocument, secondDocument);
      if (!checked) return null;
      const result = await combineDocuments(first, second, checked.accepted);
      if (result) { opened(result.document, false); tell(checked.notes); }
      return result;
    } finally { setBusy(false); }
  };
  const insert = async (target: { id: number; revision: number }, donor: { id: number; revision: number }, at: number): Promise<SavedCopy | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to insert pages.');
    if (target.id === donor.id) throw new Error('Choose two different open PDFs.');
    if (!Number.isSafeInteger(at) || at < 0) throw new Error('Choose a valid insertion boundary.');
    const targetDocument = documents.find(document => document.id === target.id);
    const donorDocument = documents.find(document => document.id === donor.id);
    if (!targetDocument || !donorDocument) throw new Error('One selected PDF is no longer open. Choose two open PDFs.');
    if (targetDocument.revision !== target.revision || donorDocument.revision !== donor.revision) throw new Error('A selected PDF changed. Choose the documents again.');
    if (at > targetDocument.pages.length) throw new Error('Choose a valid insertion boundary.');
    if (targetDocument.pages.length + donorDocument.pages.length > 4096) throw new Error('These PDFs exceed the 4,096-page insert limit.');
    setBusy(true); setError(''); setNotice('');
    try {
      const checked = await checkedSources(targetDocument, donorDocument);
      if (!checked) return null;
      const result = await insertPagesCopy(target, donor, at, checked.accepted);
      if (result) { opened(result.document, false); tell(checked.notes); }
      return result;
    } finally { setBusy(false); }
  };
  const replace = async (target: { id: number; revision: number }, donor: { id: number; revision: number }, start: number, count: number): Promise<SavedCopy | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to replace pages.');
    if (target.id === donor.id) throw new Error('Choose two different open PDFs.');
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(count) || start < 0 || count < 1) throw new Error('Choose one valid target page range.');
    const targetDocument = documents.find(document => document.id === target.id);
    const donorDocument = documents.find(document => document.id === donor.id);
    if (!targetDocument || !donorDocument) throw new Error('One selected PDF is no longer open. Choose two open PDFs.');
    if (targetDocument.revision !== target.revision || donorDocument.revision !== donor.revision) throw new Error('A selected PDF changed. Choose the documents again.');
    if (start + count > targetDocument.pages.length) throw new Error('Choose one valid target page range.');
    if (targetDocument.pages.length + donorDocument.pages.length > 4096) throw new Error('These input PDFs exceed the 4,096-page replace limit.');
    setBusy(true); setError(''); setNotice('');
    try {
      const checked = await checkedSources(targetDocument, donorDocument, [start, count]);
      if (!checked) return null;
      const result = await replacePagesCopy(target, donor, start, count, checked.accepted);
      if (result) { opened(result.document, false); tell(checked.notes); }
      return result;
    } finally { setBusy(false); }
  };
  const fillForms = async (id: number, revision: number, values: FormPatch[]): Promise<SavedCopy | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to fill this form.');
    const source = documents.find(document => document.id === id);
    if (!source || source.revision !== revision) throw new Error('This PDF changed. Reload its fields and try again.');
    if (!values.length || values.some(value => !value.fieldId)) throw new Error('Change at least one field before saving a new copy.');
    if (new Set(values.map(value => value.fieldId)).size !== values.length) throw new Error('This form contains duplicate field updates. Reload it and try again.');
    setBusy(true); setError(''); setNotice('');
    try {
      const result = await fillFormCopy(id, revision, values);
      if (result) opened(result.document, false);
      return result;
    } finally { setBusy(false); }
  };
  const createPdf = async (options: CreatePdfOptions): Promise<SavedCopy | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to create a PDF.');
    setBusy(true); setError(''); setNotice('');
    try {
      const result = await createPdfFromImage(options);
      if (result) opened(result.document, false);
      return result;
    } finally { setBusy(false); }
  };
  const createMultiImagePdf = async ({ selectionId, sourceIds, options }: { selectionId: string; sourceIds: string[]; options: CreatePdfOptions }): Promise<SavedCopy | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to create a PDF.');
    setBusy(true); setError(''); setNotice('');
    try { const result = await createPdfFromImages(selectionId, sourceIds, options); if (result) opened(result.document, false); return result; }
    finally { setBusy(false); }
  };
  const exportCurrentPageImage = async (request: PageImageExportRequest): Promise<PageImageExport | null> => {
    if (busy || closingDocument.current !== null) throw new Error('The workspace is not ready to export an image.');
    const source = documents.find(document => document.id === request.id);
    if (!source || source.revision !== request.revision || request.page < 0 || request.page >= source.pages.length) throw new Error('This page changed. Reopen image export and try again.');
    setBusy(true); setError(''); setNotice('');
    try { return await exportPageImage(request); }
    finally { setBusy(false); }
  };
  const launchCreate = () => { if (busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return; setMenu(false); setCreateOpen(true); };
  const launchMultiImageCreate = () => { if (busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return; setMenu(false); setMultiImageOpen(true); };
  const launchImageReplacement=async()=>{if(!doc||busy||redactionDraft||searchableOcrTarget||newCopyModalOpen||closingDocument.current!==null)return;const captured={id:doc.id,revision:doc.revision,page:clampPage(page,doc.pages.length)};setMenu(false);setBusy(true);setError('');try{const target=await inspectImageReplacementTarget(captured.id,captured.revision,captured.page);if(target.documentId!==captured.id||target.revision!==captured.revision||target.page!==captured.page)throw new Error('Image replacement inspection returned the wrong document revision.');setImageReplacementTarget(target);}catch(reason){setError(reason instanceof Error?reason.message:String(reason));}finally{setBusy(false);}};
  const applyImageReplacement=async(target:ImageReplacementTarget):Promise<SavedCopy|null>=>{const source=documents.find(document=>document.id===target.documentId);if(!source||source.revision!==target.revision||busy||closingDocument.current!==null)throw new Error('This document changed. Inspect the image again.');setBusy(true);setError('');setNotice('');try{return await replacePdfImageCopy(target.selectionId,target.documentId,target.revision);}finally{setBusy(false);}};
  const launchTextReplacement=async()=>{if(!doc||busy||redactionDraft||searchableOcrTarget||multiImageOpen||imageReplacementTarget||textReplacementTarget||closingDocument.current!==null)return;const captured={id:doc.id,revision:doc.revision,page:clampPage(page,doc.pages.length)};setMenu(false);setBusy(true);setError('');try{const target=await inspectTextReplacementTarget(captured.id,captured.revision,captured.page);if(target.documentId!==captured.id||target.revision!==captured.revision||target.page!==captured.page)throw new Error('Text replacement inspection returned the wrong document revision.');setTextReplacementTarget(target);}catch(reason){setError(reason instanceof Error?reason.message:String(reason));}finally{setBusy(false);}};
  const applyTextReplacement=async(target:TextReplacementTarget,replacement:string):Promise<SavedCopy|null>=>{const source=documents.find(document=>document.id===target.documentId);if(!source||source.revision!==target.revision||busy||closingDocument.current!==null)throw new Error('This document changed. Inspect the text again.');setBusy(true);setError('');setNotice('');try{return await replacePdfTextCopy(target.selectionId,target.documentId,target.revision,target.runId,replacement);}finally{setBusy(false);}};
  const launchPrint = () => { if (!textInTheWay()) setPrintOpen(true); };
  const launchPageImageExport = () => {
    if (!doc || busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    if (textInTheWay()) return;
    const currentPage = clampPage(page, doc.pages.length), size = doc.pages[clampPage(page, doc.pages.length)];
    if (!size) return;
    setMenu(false); setPageImageTarget({ id: doc.id, revision: doc.revision, page: currentPage, size });
  };
  const launchOrganizer = () => { if (busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return; if (doc) { setOrganizing(true); setView('document'); } else void open(false, true); };
  const launchCombine = () => {
    if (busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    if (documents.length < 2) { setNotice('Open two PDFs to combine them.'); return; }
    if (textInTheWay()) return;
    setMenu(false); setOrganizing(false); setView('document'); setCombineOpen(true);
  };
  const launchCompare = () => {
    if (!doc || busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    if (documents.length < 2) { setNotice('Open two PDFs to compare them.'); return; }
    if (textInTheWay()) return;
    setMenu(false); setOrganizing(false); setView('document'); closeSearch(); setBookmarksOpen(false); setCommentsOpen(false); setCompareOpen(true);
  };
  const launchForms = () => {
    if (!doc || busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null) return;
    setMenu(false); setOrganizing(false); closeSearch(); setBookmarksOpen(false); setFormsOpen(true);
  };
  const launchPageOcr = () => {
    if (!doc || busy || redactionDraft || searchableOcrTarget || newCopyModalOpen || closingDocument.current !== null || !ocr.available) return;
    if (textInTheWay()) return;
    const currentPage = clampPage(page, doc.pages.length);
    setMenu(false); setOrganizing(false); closeSearch(); setBookmarksOpen(false);
    setPageOcrTarget({ id: doc.id, revision: doc.revision, page: currentPage, name: doc.name });
  };
  const searchableCapability = { searchablePdfAvailable: ocr.searchablePdfAvailable, searchablePdfReason: ocr.searchablePdfReason, searchablePdfDpi: ocr.searchablePdfDpi, searchablePdfMaxPages: ocr.searchablePdfMaxPages, searchablePdfMaxPixels: ocr.searchablePdfMaxPixels, searchablePdfMaxWords: ocr.searchablePdfMaxWords, searchablePdfMaxTextBytes: ocr.searchablePdfMaxTextBytes, searchablePdfCharacters: ocr.searchablePdfCharacters };
  const searchableCapabilityError = validateSearchableOcrCapability(searchableCapability);
  const launchSearchableOcr = () => {
    if (!doc || busy || redactionDraft || pageOcrTarget || newCopyModalOpen || closingDocument.current !== null || searchableCapabilityError || doc.pages.length > ocr.searchablePdfMaxPages) return;
    if (textInTheWay()) return;
    setMenu(false); setOrganizing(false); closeSearch(); setBookmarksOpen(false);
    setSearchableOcrTarget({ documentId: doc.id, revision: doc.revision });
  };
  const launchSearchableKeep = () => {
    if (!doc || busy || redactionDraft || pageOcrTarget || newCopyModalOpen || closingDocument.current !== null || searchableCapabilityError) return;
    if (textInTheWay()) return;
    setMenu(false); setError('');
    setKeepTarget({ id: doc.id, revision: doc.revision, name: doc.name });
  };
  const launchLargeOcr = async () => {
    if (!doc || busy || redactionDraft || pageOcrTarget || newCopyModalOpen || closingDocument.current !== null || searchableCapabilityError) return;
    if (textInTheWay()) return;
    setMenu(false); setError('');
    try { if (await startLargeOcr(doc.id, doc.revision)) setLargeOcrRefresh(value => value + 1); }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
  };
  const createSearchableCopy = async (request: { requestId: string; documentId: number; revision: number }): Promise<SavedCopy | null> => {
    const source = documents.find(document => document.id === request.documentId);
    if (!source || source.revision !== request.revision || busy || closingDocument.current !== null) throw new Error('This document changed. Reopen searchable OCR and try again.');
    setBusy(true); setError(''); setNotice('');
    try { return await createSearchableOcrCopy(request); }
    finally { setBusy(false); }
  };
  const launchInsert = () => {
    if (busy || newCopyModalOpen || closingDocument.current !== null) return;
    if (documents.length < 2) { setNotice('Open two PDFs to insert pages into a new copy.'); return; }
    if (textInTheWay()) return;
    setMenu(false); setInsertOpen(true);
  };
  const launchReplace = (selected: number[]) => {
    if (busy || newCopyModalOpen || closingDocument.current !== null) return;
    if (documents.length < 2) { setNotice('Open two PDFs to replace pages in a new copy.'); return; }
    if (textInTheWay()) return;
    if (!selected.length || selected.some((pageNumber, index) => pageNumber !== selected[0] + index)) { setNotice('Select one contiguous target page range to replace.'); return; }
    setReplaceRange({ start: selected[0], count: selected.length }); setMenu(false); setReplaceOpen(true);
  };
  const go = (value: number, destination?: BookmarkDestination | null) => { if (doc) { const next = clampPage(value, doc.pages.length); trackPage(next); setTarget(v => ({ page: next, token: v.token + 1, destination: destination ?? null })); } };
  const applyDestinationView = (nextFit: FitMode, nextZoom: number) => { setFit(nextFit); setZoom(nextZoom); };
  const selectPageFit = () => {
    setFit('page');
    if (!doc) return;
    const current = clampPage(page, doc.pages.length);
    setTarget(value => ({ page: current, token: value.token + 1 }));
  };
  useEffect(() => {
    const listener = (event: KeyboardEvent) => {
      if (modalOpen || dialogOnScreen()) return;
      if ((event.target as HTMLElement | null)?.closest?.('dialog')) return;
      if (event.key === 'Escape' && menu) { event.preventDefault(); setMenu(false); menuButton.current?.focus(); return; }
      // Behind the open Menu, page keys and zoom do nothing; another Ctrl shortcut closes it and runs.
      if (menu) { if (!event.ctrlKey) return; if (['+', '=', '-', '_', '0', '1', '2'].includes(event.key)) { event.preventDefault(); return; } setMenu(false); }
      if (redactionDraft && (busy || event.ctrlKey)) { if (event.ctrlKey) event.preventDefault(); return; }
      if (event.ctrlKey && event.key.toLowerCase() === 'o') { event.preventDefault(); void open(); }
      if (event.ctrlKey && event.key.toLowerCase() === 'f' && doc) { event.preventDefault(); setView('document'); setOrganizing(false); setSearchOpen(true); return; }
      if (event.ctrlKey && event.key.toLowerCase() === 'p' && doc) { event.preventDefault(); if (!busy) launchPrint(); return; }
      if (event.ctrlKey && event.key.toLowerCase() === 'd' && doc) { event.preventDefault(); if (!busy) setPropertiesOpen(true); return; }
      if (event.key === 'Escape' && searchOpen) { closeSearch(); return; }
      if (event.key === 'Escape' && (commentsOpen || compareOpen || commentMode || highlightMode || penMode || shapeMode || textMode || fillMode || redactionDraft)) { event.preventDefault(); setCommentsOpen(false); setCompareOpen(false); setCommentMode(false); setHighlightMode(false); setPenMode(false); setShapeMode(false); setTextMode(false); setFillMode(false); leaveRedaction('close'); return; }
      // A refused text keeps the cursor in its field, and closing is how it can be discarded.
      if (event.ctrlKey && event.key.toLowerCase() === 'w' && view === 'document' && doc && (texts.draft?.error || fill.draft?.error)) { event.preventDefault(); void close(doc.id); return; }
      if ((event.target as HTMLElement).matches('input,select,textarea') || (event.target as HTMLElement).isContentEditable) return;
      if (event.key === 'F4') { event.preventDefault(); event.shiftKey ? setToolsOpen(v => !v) : setNav(v => !v); }
      if (event.ctrlKey && event.key === '2') { event.preventDefault(); setFit('width'); }
      if (event.ctrlKey && event.key === '1') { event.preventDefault(); setFit('none'); setZoom(100); }
      if (event.ctrlKey && event.key === '0') { event.preventDefault(); selectPageFit(); }
      if (view !== 'document' || !doc) return;
      if (event.ctrlKey && !event.altKey && ['+', '=', '-', '_'].includes(event.key)) { event.preventDefault(); changeZoom(event.key === '-' || event.key === '_' ? zoom - 25 : zoom + 25); return; }
      if (event.ctrlKey && event.key.toLowerCase() === 's') { event.preventDefault(); void save(); return; }
      if (event.ctrlKey && event.key.toLowerCase() === 'z') { event.preventDefault(); void edit({ kind: event.shiftKey ? 'redo' : 'undo' }); return; }
      if (event.ctrlKey && event.key.toLowerCase() === 'y') { event.preventDefault(); void edit({ kind: 'redo' }); return; }
      if (event.key === 'PageDown') { event.preventDefault(); go(page + 1); }
      if (event.key === 'PageUp') { event.preventDefault(); go(page - 1); }
      if (event.key === 'Home') { event.preventDefault(); go(0); }
      if (event.key === 'End') { event.preventDefault(); go(doc.pages.length - 1); }
      if (event.key.toLowerCase() === 'h' && !event.ctrlKey) leaveRedaction('pan');
      if (event.key.toLowerCase() === 'd' && !event.ctrlKey && !event.altKey && !event.metaKey && !organizing) { event.preventDefault(); launchPen(); }
      if (event.key.toLowerCase() === 's' && !event.ctrlKey && !event.altKey && !event.metaKey && !organizing) { event.preventDefault(); launchShapes(); }
      if (event.key.toLowerCase() === 'x' && !event.ctrlKey && !event.altKey && !event.metaKey && !organizing) { event.preventDefault(); launchTextBox(); }
      if (event.ctrlKey && event.key === 'Tab') { event.preventDefault(); const i = documents.findIndex(d => d.id === active); activate(documents[(i + 1) % documents.length].id); }
      if (event.ctrlKey && event.key.toLowerCase() === 'w') { event.preventDefault(); void close(doc.id); }
    };
    window.addEventListener('keydown', listener); return () => window.removeEventListener('keydown', listener);
  });
  const listed = recentFiles.filter(d => d.name.toLowerCase().includes(query.toLowerCase()) && (section !== 'Starred' || d.starred));
  const changeZoom = (value: number) => { setFit('none'); setZoom(Math.max(10, Math.min(400, value))); };
  const toolRow = (name: string, index: number) => {
    const Icon = icons[name] || FileCheck2;
    const pageOcr = name === 'Scan & OCR';
    const redaction = name === 'Redact a PDF';
    const available = toolWorks(name, ocr.available);
    const create = name === 'Create a PDF';
    const imageExport = name === 'Export a PDF';
    const combine = name === 'Combine files';
    const compare = name === 'Compare files';
    const comment = name === 'Comment';
    const forms = name === 'Fill forms';
    const fillSign = name === 'Fill & Sign';
    const disabled = busy || !!redactionDraft || newCopyModalOpen || !available || ((combine || compare) && documents.length < 2) || ((comment || forms || fillSign || imageExport || redaction || pageOcr) && !doc);
    return <button key={name} className={s.toolRow} disabled={disabled} onClick={create ? launchCreate : imageExport ? launchPageImageExport : pageOcr ? launchPageOcr : combine ? launchCombine : compare ? launchCompare : comment ? launchCommentMode : forms ? launchForms : fillSign ? launchFillSign : redaction ? launchRedaction : launchOrganizer} title={combine && documents.length < 2 ? 'Open two PDFs to combine them' : compare && documents.length < 2 ? 'Open two PDFs to compare them' : (comment || forms || fillSign || imageExport || redaction || pageOcr) && !doc ? 'Open a PDF first' : imageExport ? 'Export the current page as image' : redaction ? 'Permanently blank marked areas in a rasterized copy' : pageOcr ? (ocr.available ? 'Recognize text on the current page in English' : ocr.reason || 'OCR is unavailable in this build.') : forms ? 'Fill existing fields' : fillSign ? 'Add text, a date, ticks, crosses, dots or a picture of a signature' : available ? name : `${name} — planned, not implemented yet`}><span className={s.toolIcon} style={{ color: ['#7361b3', '#277bb4', '#239576', '#bc6b25'][index % 4] }}><Icon size={21} strokeWidth={1.7} /></span><span>{imageExport ? 'Export page as image' : name}</span></button>;
  };
  const matches = (name: string) => name.toLowerCase().includes(query.toLowerCase());
  // Plain text, not disabled buttons: nothing here can be focused or clicked.
  const plannedTools = (id: string, names: string[]) => names.length ? <section className={s.plannedTools}><h2 id={id}>Planned</h2><ul aria-labelledby={id}>{names.map(name => <li key={name}>{name}</li>)}</ul></section> : null;
  return <div className={`${s.app} ${dark ? s.dark : ''}`} onFocusCapture={event => { if (!event.target.closest('dialog')) lastWorkspaceFocus.current = event.target; }}>
    <header className={s.tabbar}>
      <div className={s.appMark}><Files size={21} /></div>
      <button ref={menuButton} className={s.menuButton} onClick={() => setMenu(v => !v)} aria-expanded={menu} aria-controls="app-menu"><Menu size={17} /> Menu</button>
      <button className={`${s.homeTab} ${view === 'home' ? s.selectedTab : ''}`} aria-label="Home" aria-current={view === 'home' ? 'page' : undefined} disabled={!!redactionDraft || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) setView('home'); }}><Home size={19} /></button>
      <div ref={tabStrip} className={s.documentTabs}>{documents.map(document => <div key={document.id} className={`${s.documentTab} ${view === 'document' && active === document.id ? s.selectedTab : ''}`}><button aria-current={view === 'document' && active === document.id ? 'page' : undefined} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={() => activate(document.id)}><File size={15} /><span>{document.name}{document.dirty || texts.unsavedIn === document.id || fill.unsavedIn === document.id ? ' *' : ''}</span>{recoveryMark(document) && <NoCrashRecoveryMark className={s.tabMark} label={recoveryMark(document)!} />}</button><IconButton icon={X} label={`Close ${document.name}`} disabled={busy || !!redactionDraft || newCopyModalOpen} penClose onClick={() => void close(document.id)} /></div>)}</div>
      <button className={s.createButton} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchCreate} title="Create a PDF from an image"><Plus size={17} /> Create</button>
      <span className={s.windowTitle}>PDF Workstation</span>
    </header>
    {menu && <div className={s.menuBackdrop} onMouseDown={event => { event.preventDefault(); setMenu(false); }} />}
    {menu && <div id="app-menu" className={s.menuPopover} {...menuKeys}>
      <button disabled={!doc?.dirty || recoveryBlocked} onClick={() => void checkpoint()}>Create manual recovery point</button>
      <button disabled={recoveryBlocked} onClick={() => void restore()}>Restore manual recovery point</button><hr />
      <button disabled={!!redactionDraft || newCopyModalOpen} onClick={() => void open()}>Open… <kbd>Ctrl+O</kbd></button><button disabled={!!redactionDraft || newCopyModalOpen} onClick={() => void open(true)}>Open sample PDF</button>
      <button disabled={!doc || busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen} onClick={() => { setMenu(false); void save(); }}>Save a copy… <kbd>Ctrl+S</kbd></button>
      <button disabled={!doc || busy || !!redactionDraft || newCopyModalOpen} onClick={launchPageImageExport}>Export page as image…</button>
      <button disabled={busy || !!redactionDraft || !!searchableOcrTarget || multiImageOpen} onClick={launchMultiImageCreate}>Create PDF from images…</button>
      <button disabled={!doc || busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen} onClick={() => void launchImageReplacement()}>Replace full-page image in a new copy…</button>
      <button disabled={!doc || busy || !!redactionDraft || !!searchableOcrTarget || multiImageOpen || !!imageReplacementTarget || !!textReplacementTarget} onClick={() => void launchTextReplacement()}>Replace strict text in a new copy…</button>
      <button disabled={!doc || busy || !!redactionDraft || newCopyModalOpen || !ocr.available} onClick={launchPageOcr} title={ocr.available ? 'Recognize text on the current page in English' : ocr.reason || 'OCR is unavailable in this build.'}>Recognize current page…</button>
      <button disabled={!doc || busy || !!redactionDraft || newCopyModalOpen || !!searchableCapabilityError} onClick={launchSearchableKeep} title={searchableCapabilityError || 'Save a copy with the same pages and searchable text.'}>Make searchable copy (keep pages)…</button>
      <button disabled={!doc || busy || !!redactionDraft || newCopyModalOpen || !!searchableCapabilityError || (doc?.pages.length ?? 0) > ocr.searchablePdfMaxPages} onClick={launchSearchableOcr} title={searchableCapabilityError || ((doc?.pages.length ?? 0) > ocr.searchablePdfMaxPages ? `Searchable OCR is limited to ${ocr.searchablePdfMaxPages} pages.` : 'Create a fixed-150-DPI searchable copy in this verified opt-in build.')}>Create searchable OCR copy…</button>
      {(doc?.pages.length ?? 0) > ocr.searchablePdfMaxPages && <button disabled={!doc || busy || !!redactionDraft || newCopyModalOpen || !!searchableCapabilityError} onClick={() => void launchLargeOcr()} title={searchableCapabilityError || 'Create a searchable copy of a large document (up to 10,000 pages). OCR runs in the background; you can keep reading.'}>Create searchable OCR copy (large document)…</button>}
      <button disabled={!!redactionDraft || newCopyModalOpen} onClick={() => { setMenu(false); launchOrganizer(); }}>Organize pages</button>
      <button disabled={!doc || busy || !!redactionDraft || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) { setMenu(false); setPropertiesOpen(true); } }}>Document properties… <kbd>Ctrl+D</kbd></button><hr />
      <button onClick={() => { setDark(v => !v); setMenu(false); }}>Switch to {dark ? 'light' : 'dark'} theme</button>
      <button disabled={busy || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) { setMenu(false); setUpdatesOpen(true); } }}>Check for updates…</button>
      <button disabled={busy || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) { setMenu(false); setNoticesOpen(true); } }}>Third-party notices…</button>
      <button onClick={() => { const about = buildSummary(ocr.available); setNotice(about); setMenu(false); void autofillOffFailed().then(failed => { if (failed) setNotice(`${about} ${autofillWarning}`); }); }}>About this build</button>
    </div>}
    {updatesOpen && <Updates blocked={updateBlocked} setBusy={setBusy} close={() => setUpdatesOpen(false)} />}
    {recoveryOffer && <RecoveryOfferDialog name={recoveryOffer.document.name} revision={recoveryOffer.offer.revision} busy={busy} error={recoveryChoiceError} keep={() => void chooseRecovery(true)} original={() => void chooseRecovery(false)} />}
    {pageTextOpen && doc && <PageText key={`${doc.id}-${doc.revision}-${page}`} document={doc} page={page} close={() => setPageTextOpen(false)} />}
    {pageOcrTarget && <PageOcrDialog key={`${pageOcrTarget.id}-${pageOcrTarget.revision}-${pageOcrTarget.page}`} target={pageOcrTarget} setBusy={setBusy} close={() => setPageOcrTarget(null)} />}
    {searchableOcrTarget && <SearchableOcrDialog key={`${searchableOcrTarget.documentId}-${searchableOcrTarget.revision}`} capability={searchableCapability} target={searchableOcrTarget} createRequestId={() => crypto.randomUUID()} create={createSearchableCopy} cancel={cancelPageOcr} opened={copy => opened(copy.document, false)} close={() => setSearchableOcrTarget(null)} />}
    {keepTarget && <SearchableKeepDialog start={async () => { const started = await startSearchableKeep(keepTarget.id, keepTarget.revision, keepTarget.name); if (started) setKeepRefresh(value => value + 1); return started !== null; }} close={() => setKeepTarget(null)} />}
    {native && <LargeOcrPanel document={doc ? { id: doc.id, revision: doc.revision } : null} refresh={largeOcrRefresh} openCopy={path => void reopen(path)} />}
    {passwordRequest && <PasswordDialog key={passwordRequest.challenge.request_id} challenge={passwordRequest.challenge} onOpened={info => { passwordBlocking.current = false; opened(info, passwordRequest.organize); setPasswordRequest(null); }} onClose={() => { passwordBlocking.current = false; setPasswordRequest(null); }} onRefused={message => { passwordBlocking.current = false; setPasswordRequest(null); setError(message); }} />}
    {printOpen && doc && <PrintDialog document={doc} page={page} setBusy={setBusy} close={() => setPrintOpen(false)} />}
    {propertiesOpen && doc && <DocumentProperties key={`${doc.id}-${doc.revision}`} document={doc} close={() => setPropertiesOpen(false)} onUnlocked={() => { setOwnerUnlocks(count => count + 1); setUnprotectedDocs(current => ({ ...current, [doc.id]: { notice: OWNER_UNLOCKED_NOTICE, revision: doc.revision, until: 'closed', edits: false } })); }} />}
    {noticesOpen && <DependencyNotices close={() => setNoticesOpen(false)} />}
    {createOpen && <CreatePdfDialog busy={busy} create={createPdf} close={() => setCreateOpen(false)} />}
    {multiImageOpen && <MultiImagePdfDialog busy={busy} choose={chooseImagePdfSources} create={createMultiImagePdf} cancel={cancelImagePdfSources} close={() => setMultiImageOpen(false)} />}
    {imageReplacementTarget&&<ImageReplacementDialog target={imageReplacementTarget} replace={applyImageReplacement} cancel={cancelImageReplacement} opened={copy=>opened(copy.document,false)} close={()=>setImageReplacementTarget(null)}/>}
    {textReplacementTarget&&<TextReplacementDialog target={textReplacementTarget} replace={applyTextReplacement} cancel={cancelTextReplacement} opened={copy=>opened(copy.document,false)} close={()=>setTextReplacementTarget(null)}/>}
    {pageImageTarget && <ExportPageImageDialog key={`${pageImageTarget.id}:${pageImageTarget.revision}:${pageImageTarget.page}`} target={pageImageTarget} busy={busy} exportPage={exportCurrentPageImage} close={() => setPageImageTarget(null)} />}
    {combineOpen && <CombineDialog documents={documents} activeId={active} busy={busy} combine={combine} close={() => setCombineOpen(false)} />}
    {insertOpen && <InsertPagesDialog documents={documents} activeId={active} busy={busy} insert={insert} close={() => setInsertOpen(false)} />}
    {replaceOpen && <ReplacePagesDialog documents={documents} activeId={active} initialRange={replaceRange} busy={busy} replace={replace} close={() => setReplaceOpen(false)} />}
    {formsOpen && doc && <FillFormsDialog key={`${doc.id}:${doc.revision}`} document={doc} formFields={formFields} error={formsLoad.request === formsRequest ? formsLoad.error : ''} busy={busy} fill={fillForms} close={() => setFormsOpen(false)} />}
    {commentEditor && doc && <CommentEditor key={`${doc.id}:${doc.revision}:${commentEditor.kind === 'edit' ? commentEditor.annotation.id : 'new'}`} draft={commentEditor} busy={busy} save={contents => commentEditor.kind === 'create-text-highlight'
      ? mutateAnnotation((current, currentPage) => createTextHighlight(current.id, current.revision, commentEditor.page, commentEditor.start, commentEditor.end, contents, currentPage))
      : commentEditor.kind === 'create' ? commentEditor.type === 'note' ? mutateAnnotation((current, currentPage) => createComment(current.id, current.revision, commentEditor.page, commentEditor.rect, contents || '', currentPage)) : mutateAnnotation((current, currentPage) => createHighlight(current.id, current.revision, commentEditor.page, commentEditor.rect, contents, currentPage))
      : commentEditor.annotation.kind === 'note' ? mutateAnnotation((current, currentPage) => updateComment(current.id, current.revision, commentEditor.annotation.id, contents || '', currentPage)) : mutateAnnotation((current, currentPage) => updateHighlight(current.id, current.revision, commentEditor.annotation.id, contents, currentPage))}
      remove={commentEditor.kind === 'edit' ? () => commentEditor.annotation.kind === 'note' ? mutateAnnotation((current, currentPage) => deleteComment(current.id, current.revision, commentEditor.annotation.id, currentPage)) : mutateAnnotation((current, currentPage) => deleteHighlight(current.id, current.revision, commentEditor.annotation.id, currentPage)) : undefined} close={() => setCommentEditor(null)} />}
    {doc && <DrawingEditor pen={pen} pageSize={index => doc.pages[index] ?? null} />}{doc && <ShapeStylePanel shapes={shapes} pageSize={index => doc.pages[index] ?? null} />}{doc && <TextBoxPanel texts={texts} pageSize={index => doc.pages[index] ?? null} />}{doc && <FillSignPanel fill={fill} pageSize={index => doc.pages[index] ?? null} />}{doc && fill.signing && <SignatureDialog use={fill.sign} cancel={fill.cancelSigning} />}
    <div className={s.globalbar}>
      <nav className={s.primaryNav} aria-label="Primary"><button className={toolsOpen && view !== 'home' ? s.selectedNav : ''} aria-pressed={toolsOpen && view !== 'home'} disabled={!!redactionDraft || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) view === 'document' ? setToolsOpen(v => !v) : setView('tools'); }}>All tools</button><button disabled>Edit</button><button disabled>Convert</button><button disabled>E-sign</button></nav>
      <div className={s.globalActions}><IconButton icon={Search} label="Find text" disabled={!doc || busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen} active={searchOpen} onClick={() => { if (!newCopyModalOpen) { setView('document'); setOrganizing(false); searchOpen ? closeSearch() : setSearchOpen(true); } }} /><span className={s.divider} /><IconButton icon={Undo2} label="Undo" disabled={busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen || (!doc?.can_undo && !pen.pending)} penSurface={!!pen.pending} onClick={() => { if (pen.pending) pen.undoStroke(); else void edit({ kind: 'undo' }); }} /><IconButton icon={Redo2} label="Redo" disabled={busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen || !doc?.can_redo} onClick={() => void edit({ kind: 'redo' })} /><IconButton icon={Save} label="Save a copy" penSave disabled={busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen || !doc} onClick={() => void save()} /><IconButton icon={Printer} label="Print" disabled={busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen || !doc} onClick={() => { if (!searchableOcrTarget && !newCopyModalOpen) launchPrint(); }} /><IconButton icon={Sun} label="Toggle theme" onClick={() => setDark(v => !v)} /><IconButton icon={CircleHelp} label="Build information" onClick={() => setNotice(buildSummary(ocr.available))} /><button className={s.openButton} onClick={() => void open()} disabled={busy || !!redactionDraft || !!searchableOcrTarget || newCopyModalOpen}><FolderOpen size={16} /> {busy ? 'Working…' : 'Open a file'}</button></div>
    </div>
    <div className={s.messageBars}>
    {(error || notice || lostDrawing) && <div className={`${s.banner} ${error || lostDrawing ? s.error : ''}`} data-pen-passthrough="" role={error || lostDrawing ? 'alert' : 'status'}><span>{[error || notice, lostDrawing].filter(Boolean).join(' ')}</span>{error && showsQuarantineFolder(error) && <button onClick={revealQuarantine}>Show quarantine folder</button>}<IconButton icon={X} label="Dismiss message" onClick={() => { setError(''); setNotice(''); setLostDrawing(''); }} /></div>}
    {fromWindows.failure && <div className={`${s.banner} ${s.error} ${s.failedFiles}`} data-pen-passthrough="" role="alert"><span>{fromWindows.failure}</span><IconButton icon={X} label="Dismiss message about files from Windows" onClick={fromWindows.dismiss} /></div>}
    <WaitingFilesNotice files={fromWindows.files} reading={fromWindows.reading} cancel={fromWindows.cancel} />
    {closingWithFiles && <ConfirmDialog title="Close without opening them?" message={WAITING_WHEN_CLOSING} confirmLabel="Close" onCancel={() => setClosingWithFiles(false)} onConfirm={() => void closeWindow()} />}
    {startWait && <div className={s.banner} role="status">Getting crash recovery ready. This usually takes less than 15 seconds.</div>}
    <NoCrashRecoveryStatus className={s.banner} hiddenClassName={s.visuallyHidden} notice={onScreen === undefined ? undefined : unprotectedDocs[onScreen]?.notice} others={[NO_CRASH_RECOVERY, PARTLY_NO_CRASH_RECOVERY].map(label => ({ label, names: documents.filter(document => document.id !== onScreen && recoveryMark(document) === label).map(document => document.name) }))} />
    {doc && recoveryBlockedDocs[doc.id] && <RecoveryBlockedBanner className={s.banner} notice={recoveryBlockedDocs[doc.id].notice} busy={busy} setAside={() => void setAside(doc.id)} showFolder={revealQuarantine} />}
    </div>
    {native && <SearchableKeepPanel refresh={keepRefresh} openCopy={path => void reopen(path)} />}
    <main className={s.main}>
      {view === 'home' ? <>
        <aside className={s.homeSidebar} aria-label="Home navigation"><h2>Home</h2>{['Recent', 'Starred'].map(item => <button key={item} className={section === item ? s.sidebarSelected : ''} aria-current={section === item ? 'true' : undefined} onClick={() => setSection(item)}>{item === 'Recent' ? <Home size={18} /> : <Star size={18} />}{item}</button>)}<div className={s.sidebarCaption}>FILES</div><button onClick={() => void open()}><FolderOpen size={18} /> Your computer</button><div className={s.sidebarBottom}><ShieldCheck size={16} /><span>Local files. Yours to keep.</span></div></aside>
        <section className={s.homeContent}><div className={s.homeHeading}><div><p className={s.eyebrow}>YOUR WORKSPACE</p><h1>Work with your PDFs.</h1></div><button className={s.outlineButton} disabled={newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) setView('tools'); }}>See all tools <ArrowUpRight size={16} /></button></div>
          <div className={s.quickCards}>{['Edit a PDF', 'Export a PDF', 'Combine files', 'Fill forms'].map((name, i) => { const Icon = icons[name]; return <div className={s.quickCard} key={name}><span style={{ color: ['#7260b4', '#2c80b2', '#25876b', '#b86a25'][i] }}><Icon size={29} strokeWidth={1.5} /></span><h3>{name === 'Export a PDF' ? 'Export page as image' : name}</h3><p>{['Update text and images.', 'Save the current page as an image.', 'Bring documents together.', 'Fill supported existing text fields.'][i]}</p><span className={s.planned}>{!toolWorks(name, ocr.available) ? 'Planned' : name === 'Combine files' ? 'Available with two open PDFs' : 'Available with an open PDF'}</span></div>; })}</div>
          <div className={s.recentHeader}><h2>{section}</h2><div className={s.recentControls}><button className={s.textButton} disabled={recentFiles.every(file => file.starred)} onClick={() => setClearingHistory(true)}>Clear file history</button><label className={s.search}><Search size={16} /><input autoComplete="off" aria-label="Search recent files" placeholder="Search your files" value={query} onChange={e => setQuery(e.target.value)} /></label><IconButton icon={List} label="List view" active /></div></div>
          <div className={s.tableHeading}><span>NAME</span><span>LOCATION</span><span>PAGES</span><span /></div>
          {listed.map(file => <div className={s.fileRow} key={file.path}><button disabled={busy} onClick={() => void reopen(file.path)}><FileImage size={25} /><span>{file.name}<small>PDF document</small></span></button><span title={file.path}>This computer</span><span>{file.pages}</span><IconButton icon={Star} label={`${file.starred ? 'Unstar' : 'Star'} ${file.name}`} active={file.starred} onClick={() => setRecentFiles(list => list.map(item => item.path === file.path ? { ...item, starred: !item.starred } : item))} /></div>)}
          {!listed.length && <div className={s.empty}><div className={s.emptyIcon}><Files size={36} strokeWidth={1.25} /></div><h3>{query ? 'No matching files' : section === 'Starred' ? 'Keep important files close' : 'Your documents start here'}</h3><p>{query ? 'Try another file name.' : section === 'Starred' ? 'Star an open file to find it here.' : 'Open a PDF from your computer to start reading.'}</p>{!query && section !== 'Starred' && <><button className={s.openButton} onClick={() => void open()} disabled={busy}>Open a file</button><button className={s.textButton} onClick={() => void open(true)} disabled={busy}>Explore a sample PDF <ChevronRight size={15} /></button></>}</div>}
          <p className={s.foundationNote}>Working now: {workingTools(ocr.available)} · More tools are in development{!native ? ' · Browser preview' : ''}</p>
        </section>
      </> : view === 'tools' ? <section className={s.toolsCatalog}><div className={s.catalogHeading}><div><p className={s.eyebrow}>THE COMPLETE WORKSPACE</p><h1>All tools</h1><p>{workingSummary(ocr.available)} Other advanced tools are planned for later milestones.</p></div><label className={s.search}><Search size={16} /><input autoComplete="off" aria-label="Search tools" placeholder="Find a tool" value={query} onChange={e => setQuery(e.target.value)} /></label></div>{toolGroups.map(group => { const tools = group.tools.filter(name => !toolPlanned(name) && matches(name)); return tools.length ? <section key={group.name}><h2>{group.name}</h2><div className={s.catalogGrid}>{tools.map((name, i) => <div className={s.catalogCard} key={name}>{toolRow(name, i)}<span className={s.planned}>{toolWorks(name, ocr.available) ? 'Available' : 'Not available yet'}</span></div>)}</div></section> : null; })}{plannedTools('planned-tools', toolGroups.flatMap(group => group.tools).filter(name => toolPlanned(name) && matches(name)))}</section> : doc ? <>
        {toolsOpen && <aside className={s.toolsPanel} aria-label="All tools"><div className={s.panelHeading}><h2>All tools</h2><IconButton icon={PanelLeftClose} label="Collapse all tools" disabled={newCopyModalOpen} onClick={() => {if(!newCopyModalOpen)setToolsOpen(false);}} /></div>{['Export a PDF', 'Edit a PDF', 'Create a PDF', 'Combine files', 'Organize pages', 'Comment', 'Compare files', 'Fill forms', 'Redact a PDF', 'Scan & OCR', 'Protect a PDF', 'Compress a PDF'].filter(name => !toolPlanned(name)).map(toolRow)}<button className={s.textButton} disabled={!!redactionDraft || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) setView('tools'); }}>View all tools <ChevronRight size={15} /></button>{plannedTools('planned-panel-tools', ['Edit a PDF', 'Protect a PDF', 'Compress a PDF'])}<div className={s.panelNote}>Working now: {workingTools(ocr.available)}. More tools are in development.</div></aside>}
        {!organizing && <h1 className={s.srOnly}>{doc.name}</h1>}
        {organizing ? <Organizer key={doc.id} document={doc} currentPage={page} pageLabels={pageLabels} labelEditsPending={!!doc.label_edits} busy={busy} edit={edit} save={save} split={split} crop={crop} resetCrop={resetCrop} insert={launchInsert} replace={launchReplace} close={() => setOrganizing(false)} /> : <div className={s.documentArea}><Viewer key={doc.id} textAccess={ownerUnlocks} document={doc} zoom={zoom} fit={fit} target={target} onPage={trackPage} onView={applyDestinationView} hand={hand} search={activeSearch} annotations={annotations?.status === 'supported' ? annotations.annotations : []} commentMode={commentMode} highlightMode={highlightMode} redactions={redactionDraft?.pages ?? null} annotationAvailable={annotations?.status === 'supported'} annotationInteractive={commentMode && !hand && !highlightMode && !redactionDraft} onCommentCreate={beginComment} onHighlightCreate={beginHighlight} onRedactionCreate={addRedaction} onAnnotationSelect={selectAnnotation} onTextSelection={receiveTextHighlightSelection} pen={pen.view} shapes={shapes.view} texts={texts.view} fill={fill.view} /><PenOptions pen={pen} /><ShapeOptions shapes={shapes} /><TextBoxOptions texts={texts} page={clampPage(page, doc.pages.length)} discard={() => { if (texts.holds()) setDiscardText('box'); else texts.discard(); }} /><FillSignOptions fill={fill} page={clampPage(page, doc.pages.length)} discard={() => { if (fill.holds()) setDiscardFill('text'); else fill.discard(); }} /><div className={s.quickToolbar}><IconButton icon={MousePointer2} label="Select text on page" disabled={newCopyModalOpen || busy && !!redactionDraft} active={!hand && !commentMode && !highlightMode && !penMode && !shapeMode && !textMode && !fillMode && !redactionDraft} onClick={() => { if (!newCopyModalOpen) leaveRedaction('select'); }} /><IconButton icon={Highlighter} label="Highlight selected text" disabled={busy || !!redactionDraft || newCopyModalOpen || !textHighlightSelection || annotations?.status !== 'supported'} onPointerDown={captureTextHighlightSelection} onClick={beginTextHighlight} /><IconButton icon={Hand} label="Pan document" disabled={newCopyModalOpen || busy && !!redactionDraft} active={hand} onClick={() => { if (!newCopyModalOpen) leaveRedaction('pan'); }} /><IconButton icon={Type} label="Read and copy page text" disabled={!!redactionDraft || newCopyModalOpen} onClick={() => { if (!newCopyModalOpen) setPageTextOpen(true); }} /><span className={s.horizontalDivider} /><IconButton icon={MessageSquare} label="Add comment" active={commentMode} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchCommentMode} /><IconButton icon={Highlighter} label="Add area highlight" active={highlightMode} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchHighlightMode} /><IconButton icon={Pencil} label="Draw (D)" active={penMode} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchPen} /><IconButton icon={Shapes} label="Draw shapes (S)" active={shapeMode} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchShapes} /><IconButton icon={TextCursorInput} label="Add text box (X)" active={textMode} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchTextBox} /><IconButton icon={Type} label="Fill existing fields" disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchForms} /><IconButton icon={Signature} label="Fill & Sign" active={fillMode} disabled={busy || !!redactionDraft || newCopyModalOpen} onClick={launchFillSign} /><span className={s.horizontalDivider} /><IconButton icon={MoreHorizontal} label="Customize quick tools" disabled /></div></div>}
        {!organizing && redactionDraft && doc && <RedactPanel document={doc} draft={redactionDraft} page={clampPage(page, doc.pages.length)} busy={busy} change={setRedactionDraft} go={go} review={currentReview?.result ?? null} textFailure={currentReview?.textFailure ?? ''} startReview={() => void reviewMarks()} back={() => setRedactionReview(null)} apply={searchable => void applyRedaction(searchable)} close={() => leaveRedaction('close')} />}
        {!organizing && compareOpen && <ComparePanel documents={documents} activeId={active} blocked={busy || !!redactionDraft || modalOpen} waiting={textInTheWay} show={showPage} close={() => setCompareOpen(false)} />}
        {!organizing && commentsOpen && doc && <CommentsPanel key={`${doc.id}-${doc.revision}`} document={doc} page={page} annotations={annotations} error={annotationsLoad.request === annotationsRequest ? annotationsLoad.error : ''} selectedId={commentEditor?.kind === 'edit' ? commentEditor.annotation.id : null} onAddComment={addCommentOnCurrentPage} onAddHighlight={addHighlightOnCurrentPage} onSelect={selectAnnotation} onSelectDrawing={drawing => { go(drawing.page); pen.select(drawing); }} onSelectShape={(key, shapePage) => { go(shapePage); shapes.selectKey(key); }} onSelectTextBox={(key, boxPage) => { go(boxPage); texts.selectKey(key); }} close={() => setCommentsOpen(false)} />}
        {!organizing && bookmarksOpen && <BookmarksPanel key={doc.id} document={doc} blocked={overlaysBlocked} onFailure={overlayFailure(doc.id)} page={clampPage(page, doc.pages.length)} go={go} close={() => setBookmarksOpen(false)} onDocument={updateDocument} onSending={trackOverlayEdit(doc.id)} />}
        {!organizing && searchOpen && !bookmarksOpen && <SearchPanel key={`${doc.id}-${doc.revision}`} document={doc} go={go} close={closeSearch} onHighlights={receiveSearch} />}
        {!organizing && nav && !searchOpen && !bookmarksOpen && labelsOpen && <PageLabelsPanel key={doc.id} document={doc} blocked={overlaysBlocked} onFailure={overlayFailure(doc.id)} page={clampPage(page, doc.pages.length)} close={() => setLabelsOpen(false)} onDocument={updateDocument} onSending={trackOverlayEdit(doc.id)} />}
        {!organizing && nav && !searchOpen && !bookmarksOpen && !labelsOpen && attachmentsOpen && <AttachmentsPanel key={`${doc.id}-${ownerUnlocks}`} document={doc} blocked={busy} close={() => setAttachmentsOpen(false)} onBusy={setBusy} onClosedResult={(message, failed) => (failed ? setError : setNotice)(message)} />}
        {!organizing && nav && !searchOpen && !bookmarksOpen && !labelsOpen && !attachmentsOpen && <aside className={s.pagesPanel} aria-label="Pages"><div className={s.panelHeading}><h2>Pages</h2><IconButton icon={X} label="Close pages" onClick={() => setNav(false)} /></div><button onClick={() => setBookmarksOpen(true)}>Bookmarks</button><button onClick={() => setLabelsOpen(true)}>Page labels</button><button onClick={() => setAttachmentsOpen(true)}>Attachments</button><PageList key={`${doc.id}:${doc.revision}:${doc.pages.length}`} document={doc} page={page} pageLabels={pageLabels} go={go} /></aside>}
        <aside className={s.rightRail} aria-label="Panels and page controls"><div><IconButton icon={MessageSquare} label="Comments" active={commentsOpen} disabled={busy || !!redactionDraft} onClick={() => { closeSearch(); setBookmarksOpen(false); setOrganizing(false); setCommentsOpen(value => !value); }} /><IconButton icon={Bookmark} label="Bookmarks" active={bookmarksOpen} onClick={() => { closeSearch(); setCommentsOpen(false); setOrganizing(false); setBookmarksOpen(v => !v); }} /><IconButton icon={Files} label="Pages" active={nav && !bookmarksOpen && !searchOpen} onClick={() => { closeSearch(); setCommentsOpen(false); setBookmarksOpen(false); setNav(v => !v); }} /></div><div className={s.pageControls}><IconButton icon={ChevronLeft} label="Previous page" disabled={page === 0} onClick={() => go(page - 1)} /><input autoComplete="off" aria-label="Page number" key={`${doc.id}-${page}`} type="number" min={1} max={doc.pages.length} defaultValue={page + 1} onKeyDown={e => { if (e.key === 'Enter') go(Number(e.currentTarget.value) - 1); }} onBlur={e => go(Number(e.currentTarget.value) - 1)} /><span className={s.pageCount}>/ {doc.pages.length}</span><IconButton icon={ChevronRight} label="Next page" disabled={page === doc.pages.length - 1} onClick={() => go(page + 1)} /><span className={s.horizontalDivider} /><IconButton icon={RotateCw} label="Rotate view" disabled /><IconButton icon={Maximize} label="Fit width" active={fit === 'width'} onClick={() => setFit('width')} /><IconButton icon={Minimize2} label="Fit page" active={fit === 'page'} onClick={selectPageFit} /><IconButton icon={ZoomIn} label="Zoom in" onClick={() => changeZoom(zoom + 25)} /><IconButton icon={ZoomOut} label="Zoom out" onClick={() => changeZoom(zoom - 25)} /></div></aside>
      </> : null}
    </main>
    <footer className={s.statusbar}><span style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{view === 'document' && doc ? (() => { const currentPage = clampPage(page, doc.pages.length); const label = pageLabelFor(pageLabels, currentPage); return <>Page {currentPage + 1}{label !== null && <> · Label: {pageLabelDescription(label)}</>} · {(doc.pages[currentPage].width / 72).toFixed(2)} × {(doc.pages[currentPage].height / 72).toFixed(2)} in</>; })() : 'PDF Workstation'}</span><span aria-live="polite">{busy ? 'Working…' : view === 'document' && doc ? `${doc.name} · ${doc.dirty || texts.unsavedIn === doc.id || fill.unsavedIn === doc.id ? 'Unsaved changes' : 'Source preserved'}` : 'Files stay on your computer'}</span>{view === 'document' ? <select aria-label="Zoom" value={fit === 'none' ? zoom : fit} onChange={e => e.target.value === 'width' ? setFit('width') : e.target.value === 'page' ? selectPageFit() : changeZoom(Number(e.target.value))}><option value="width">Fit width</option><option value="page">Fit page</option>{Array.from(new Set([10,25,50,75,100,125,150,200,300,400,zoom])).sort((a,b) => a-b).map(z => <option value={z} key={z}>{z}%</option>)}</select> : <span>Local workspace</span>}</footer>
    {discardMarks !== null && <ConfirmDialog title="Discard unsaved edits?" message={`${markedAreas === 1 ? 'The marked area' : `The ${markedAreas.toLocaleString('en-US')} marked areas`} will be lost. Your original PDF has not been modified.`} confirmLabel="Discard and close" onCancel={() => setDiscardMarks(null)} onConfirm={() => leaveRedaction(discardMarks, true)} />}
    {clearingHistory && <ConfirmDialog title="Clear file history?" message="Files without a star are removed from this list. Starred files stay. No PDF is deleted." confirmLabel="Clear history" onCancel={() => setClearingHistory(false)} onConfirm={() => { historyNotCleared.current = true; setRecentFiles(list => list.filter(file => file.starred)); setClearingHistory(false); }} />}
    {discardDrawing !== null && <ConfirmDialog title="Discard unsaved edits?" message="All drawings that have not been saved will be lost, including any you have not finished. Your original PDF has not been modified." confirmLabel="Discard and close" onCancel={() => setDiscardDrawing(null)} onConfirm={confirmDiscardDrawing} />}
    {discardFill !== null && <ConfirmDialog title={discardFill === 'text' ? 'Discard this text?' : 'Discard unsaved edits?'} message="The text you are typing has not been added and will be lost. Your original PDF has not been modified." confirmLabel={discardFill === 'text' ? 'Discard text' : 'Discard and close'} onCancel={() => setDiscardFill(null)} onConfirm={confirmDiscardFill} />}
    {markWarning !== null && <ConfirmDialog title="Save this copy?" message={markWarning.message} confirmLabel="Save anyway" onCancel={() => markWarning.answer(false)} onConfirm={() => markWarning.answer(true)} />}
    {discardText !== null && <ConfirmDialog title={discardText === 'box' ? 'Discard this text box?' : 'Discard unsaved edits?'} message="The text box you are typing has not been added and will be lost. Your original PDF has not been modified." confirmLabel={discardText === 'box' ? 'Discard text box' : 'Discard and close'} onCancel={() => setDiscardText(null)} onConfirm={confirmDiscardText} />}
    {recoveryLocked.size > 0 ? (() => { const locked = documents.find(document => recoveryLocked.has(document.id)); return locked ? <ConfirmDialog title="Recovery confirmation failed" message="This PDF is locked because an edit may already be saved in recovery. Close it, then reopen the source PDF and choose Keep recovered edits or Open original." confirmLabel="Retry closing tab" onCancel={() => setError('Close this recovery-locked PDF before continuing.')} onConfirm={() => void close(locked.id)} /> : null; })() : pendingClose !== null && <ConfirmDialog title="Discard unsaved edits?" message={`Edits that are not in a saved copy will be lost. Save a copy before closing to keep your changes. Your original PDF has not been modified.${pendingClose === 'window' && fromWindows.files.length ? ` ${WAITING_WHEN_CLOSING}` : ''}`} confirmLabel="Discard and close" onCancel={() => setPendingClose(null)} onConfirm={() => { const pending = pendingClose; if (pending === 'window') void discardAndCloseWindow(); else { setPendingClose(null); void close(pending, true); } }} />}
  </div>;
}
