import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import ConfirmDialog from './ConfirmDialog';
import LargeOcrPanel from './LargeOcrPanel';
import Viewer from './Viewer';
import { documentAnnotations, editPages, openDocument, redactDocument, reopenDocument, reviewRedaction, saveCopy } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native:true, ocrCapability:vi.fn().mockResolvedValue({available:false,reason:'OCR is unavailable in this build.',language:null}), openDocument:vi.fn(), reopenDocument:vi.fn(), closeDocument:vi.fn(), editPages:vi.fn(), saveCopy:vi.fn(), splitDocument:vi.fn(), cropPages:vi.fn(), resetCrops:vi.fn(), combineDocuments:vi.fn(), insertPagesCopy:vi.fn(), replacePagesCopy:vi.fn(), documentFormFields:vi.fn(), fillFormCopy:vi.fn(), documentAnnotations:vi.fn(), documentPageLabels:vi.fn(), createPdfFromImage:vi.fn(), exportPageImage:vi.fn(), redactDocument:vi.fn(), reviewRedaction:vi.fn(), redactionProgress:vi.fn(async()=>null), cancelRedaction:vi.fn(async()=>true), createComment:vi.fn(), updateComment:vi.fn(), deleteComment:vi.fn(), createHighlight:vi.fn(), createTextHighlight:vi.fn(), updateHighlight:vi.fn(), deleteHighlight:vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow:()=>({ onCloseRequested:vi.fn(async()=>()=>{}), onDragDropEvent:vi.fn(async()=>()=>{}) }) }));
vi.mock('./LargeOcrPanel', () => ({ default:()=>null }));
vi.mock('./Viewer', () => ({ default:(props:{redactions:Record<number,unknown[]>|null;target:{page:number};onRedactionCreate:(page:number,rect:{x:number;y:number;width:number;height:number})=>void;onTextSelection:(selection:{id:number;page:number;revision:number;start:number;end:number},source:{id:number;page:number;revision:number})=>void}) => <div><button onClick={() => props.onRedactionCreate(0,{x:61.2,y:79.2,width:122.4,height:158.4})}>Draw valid redaction</button><button onClick={() => props.onRedactionCreate(0,{x:-1,y:0,width:1,height:1})}>Draw invalid redaction</button><button onClick={() => props.onTextSelection({id:7,page:0,revision:4,start:1,end:2},{id:7,page:0,revision:4})}>Select source text</button></div> }));

const source:DocumentInfo={id:7,name:'source.pdf',path:'C:/source.pdf',pages:[{width:612,height:792},{width:792,height:612}],revision:4,dirty:false,can_undo:false,can_redo:false};
const output:DocumentInfo={id:8,name:'redacted.pdf',path:'C:/redacted.pdf',pages:source.pages,revision:0,dirty:false,can_undo:false,can_redo:false};
let keydown:((event:KeyboardEvent)=>void)|undefined;
const saved={kind:'saved' as const,saved:{path:output.path,document:output},searchable:false,leftOut:0,imageOnly:[]};
beforeEach(() => { vi.clearAllMocks(); vi.mocked(reviewRedaction).mockResolvedValue({edges:[],tooLarge:[],unclear:[],textAvailable:false}); vi.mocked(documentAnnotations).mockResolvedValue({documentId:7,revision:4,status:'supported',reason:null,annotations:[],drawings:[],viewOnly:[],viewOnlyTruncated:0}); const storage=new Map(); keydown=undefined; vi.stubGlobal('window',{localStorage:{getItem:(key:string)=>storage.get(key)??null,setItem:(key:string,value:string)=>storage.set(key,value)},addEventListener:(type:string,listener:(event:KeyboardEvent)=>void)=>{if(type==='keydown')keydown=listener;},removeEventListener:vi.fn()}); });
afterEach(() => vi.unstubAllGlobals());
const marksOn=(ui:ReactTestRenderer,page:number)=>(ui.root.findByType(Viewer).props.redactions as Record<number,unknown[]>)[page]?.length??0;
const namedButton=(ui:ReactTestRenderer,name:string)=>ui.root.findAllByType('button').find(button=>button.children.join('')===name)!;
async function open(ui:ReactTestRenderer){vi.mocked(openDocument).mockResolvedValue({status:'opened',document:source});await act(async()=>namedButton(ui,'Open a file').props.onClick());}
async function launch(ui:ReactTestRenderer){act(()=>ui.root.findByProps({'aria-label':'Home'}).props.onClick());act(()=>ui.root.findAllByType('button').find(button=>button.children.includes('All tools'))!.props.onClick());act(()=>ui.root.findAllByType('button').find(button=>button.props.title==='Permanently blank marked areas in a rasterized copy')!.props.onClick());}

it('sends captured page-point rectangles and retains the draft on picker cancel',async()=>{
  vi.mocked(redactDocument).mockResolvedValueOnce(null).mockResolvedValueOnce(saved);
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);act(()=>namedButton(ui,'Select source text').props.onClick());await act(async()=>{await Promise.resolve();await Promise.resolve();});await launch(ui);
  expect(ui.root.findByType(Viewer).props.redactions).toEqual({});
  act(()=>namedButton(ui,'Draw invalid redaction').props.onClick());expect(marksOn(ui,0)).toBe(0);expect(JSON.stringify(ui.toJSON())).toContain('That area was not added');
  act(()=>namedButton(ui,'Draw valid redaction').props.onClick());expect(marksOn(ui,0)).toBe(1);
  expect(ui.root.findByProps({'aria-label':'Highlight selected text'}).props.disabled).toBe(true);
  expect(ui.root.findByProps({'aria-label':'Fill existing fields'}).props.disabled).toBe(true);
  act(()=>keydown!({key:'s',ctrlKey:true,preventDefault:vi.fn(),target:{matches:()=>false}} as unknown as KeyboardEvent));
  act(()=>keydown!({key:'z',ctrlKey:true,preventDefault:vi.fn(),target:{matches:()=>false}} as unknown as KeyboardEvent));
  expect(saveCopy).not.toHaveBeenCalled();expect(editPages).not.toHaveBeenCalled();expect(marksOn(ui,0)).toBe(1);
  await act(async()=>namedButton(ui,'Review…').props.onClick());await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  expect(redactDocument).toHaveBeenLastCalledWith({id:7,revision:4,pages:[{page:0,rectangles:[{x:61.2,y:79.2,width:122.4,height:158.4}]}],reviewed:[],searchable:null});
  expect(reviewRedaction).toHaveBeenCalledExactlyOnceWith({id:7,revision:4,pages:[{page:0,rectangles:[{x:61.2,y:79.2,width:122.4,height:158.4}]}]});
  expect(ui.root.findAllByProps({'aria-label':'Redact a PDF'})).toHaveLength(1);
  await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  expect(ui.root.findAllByProps({'aria-label':'Redact a PDF'})).toHaveLength(0);
  expect(JSON.stringify(ui.toJSON())).toContain('redacted.pdf');
  act(()=>ui.unmount());
});

/** One key press as a browser handles it: after the listeners, an Escape that nobody prevented cancels the dialog on top, also one these listeners just opened. */
const press=(ui:ReactTestRenderer,key:string)=>{
  let prevented=false;
  act(()=>keydown!({key,ctrlKey:false,preventDefault:()=>{prevented=true;},target:{matches:()=>false}} as unknown as KeyboardEvent));
  if(key!=='Escape'||prevented)return;
  const top=ui.root.findAllByType('dialog').at(-1);
  if(top)act(()=>top.props.onCancel({preventDefault(){}}));
};
const click=(ui:ReactTestRenderer,label:string)=>act(()=>ui.root.findByProps({'aria-label':label}).props.onClick());
const panels=(ui:ReactTestRenderer)=>ui.root.findAllByProps({'aria-label':'Redact a PDF'}).length;
const leaving:[string,boolean,(ui:ReactTestRenderer)=>void][]=[['Escape',false,ui=>press(ui,'Escape')],['H',true,ui=>press(ui,'h')],['Select',false,ui=>click(ui,'Select text on page')],['Pan',true,ui=>click(ui,'Pan document')],['the close button',false,ui=>click(ui,'Close redaction')]];

it.each(leaving)('asks before %s throws marked areas away, and leaves at once when there are none',async(_name,pans,leave)=>{
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);
  leave(ui);expect(ui.root.findAllByType(ConfirmDialog)).toHaveLength(0);expect(panels(ui)).toBe(0);expect(ui.root.findByType(Viewer).props.hand).toBe(pans);
  await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  leave(ui);expect(ui.root.findByType(ConfirmDialog).props.message).toContain('The 2 marked areas will be lost.');expect([panels(ui),marksOn(ui,0),ui.root.findByType(Viewer).props.hand]).toEqual([1,2,false]);
  press(ui,'h');act(()=>ui.root.findByType(ConfirmDialog).props.onCancel());expect(ui.root.findAllByType(ConfirmDialog)).toHaveLength(0);expect([panels(ui),marksOn(ui,0)]).toEqual([1,2]);
  leave(ui);press(ui,'Escape');expect(ui.root.findAllByType(ConfirmDialog)).toHaveLength(0);expect(marksOn(ui,0)).toBe(2);
  leave(ui);act(()=>ui.root.findByType(ConfirmDialog).props.onConfirm());expect(ui.root.findAllByType(ConfirmDialog)).toHaveLength(0);expect(panels(ui)).toBe(0);
  expect(ui.root.findByType(Viewer).props.redactions).toBeNull();expect(ui.root.findByType(Viewer).props.hand).toBe(pans);expect(redactDocument).not.toHaveBeenCalled();act(()=>ui.unmount());
});

it('refuses to open a finished large OCR copy while areas are marked, and opens it once they are gone',async()=>{
  vi.mocked(reopenDocument).mockResolvedValue({status:'opened',document:output});
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  const openCopy=()=>act(async()=>{ui.root.findByType(LargeOcrPanel).props.openCopy(output.path);});
  await openCopy();expect(reopenDocument).not.toHaveBeenCalled();expect(marksOn(ui,0)).toBe(1);expect(JSON.stringify(ui.toJSON())).toContain('Finish the current operation or dialog before opening another PDF.');
  act(()=>namedButton(ui,'Clear all').props.onClick());await openCopy();expect(reopenDocument).toHaveBeenCalledWith(output.path);act(()=>ui.unmount());
});

it('keeps comment editing, which would drop the marks, out of reach while areas are marked',async()=>{
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);
  for(const label of ['Comments','Add comment','Add area highlight','Draw (D)'])expect(ui.root.findByProps({'aria-label':label}).props.disabled,label).toBe(true);
  act(()=>ui.unmount());
});

it('sends what the review found, shows why a copy could not be made searchable, and reports the text of the saved copy',async()=>{
  vi.mocked(reviewRedaction).mockResolvedValue({edges:[{page:0,mark:0}],tooLarge:[1],unclear:[],textAvailable:true});
  vi.mocked(redactDocument).mockResolvedValueOnce({kind:'textFailed',reason:'It took too long. (Page 1.)'}).mockResolvedValueOnce({...saved,searchable:true,leftOut:3,imageOnly:[1]});
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  await act(async()=>namedButton(ui,'Review…').props.onClick());
  const tick=(label:string)=>act(()=>ui.root.findAllByType('label').find(item=>item.children.includes(label))!.findByType('input').props.onChange({target:{checked:true}}));
  tick('I looked at these boxes');tick('Leave these pages as pictures without text');
  await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  expect(redactDocument).toHaveBeenLastCalledWith(expect.objectContaining({reviewed:[{page:0,mark:0}],searchable:[1]}));
  expect(marksOn(ui,0)).toBe(1);expect(JSON.stringify(ui.toJSON())).toContain('It took too long. (Page 1.)');expect(namedButton(ui,'Create a copy without searchable text…')).toBeDefined();
  await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  expect(ui.root.findAllByProps({'aria-label':'Redact a PDF'})).toHaveLength(0);
  expect(JSON.stringify(ui.toJSON())).toContain('Searchable by OCR. Some words may be wrong or missing. 3 words on or near marked lines were left out. Pages without searchable text: 2.');act(()=>ui.unmount());
});

it('asks for a new review once the marks have changed',async()=>{
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  await act(async()=>namedButton(ui,'Review…').props.onClick());expect(namedButton(ui,'Create redacted copy…')).toBeDefined();
  act(()=>namedButton(ui,'Draw valid redaction').props.onClick());expect(namedButton(ui,'Create redacted copy…')).toBeUndefined();
  await act(async()=>namedButton(ui,'Review…').props.onClick());expect(reviewRedaction).toHaveBeenCalledTimes(2);expect(namedButton(ui,'Create redacted copy…')).toBeDefined();
  vi.mocked(reviewRedaction).mockRejectedValue('Redaction was cancelled.');act(()=>namedButton(ui,'Back').props.onClick());
  await act(async()=>namedButton(ui,'Review…').props.onClick());expect(namedButton(ui,'Create redacted copy…')).toBeUndefined();expect(JSON.stringify(ui.toJSON())).toContain('Redaction was cancelled.');act(()=>ui.unmount());
});

it('retains marked areas after a native refusal',async()=>{
  vi.mocked(redactDocument).mockRejectedValue(new Error('Unsupported source'));
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  await act(async()=>namedButton(ui,'Review…').props.onClick());await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  expect(marksOn(ui,0)).toBe(1);expect(JSON.stringify(ui.toJSON())).toContain('Unsupported source');act(()=>ui.unmount());
});

it('blocks visible document switching and closing while areas are marked',async()=>{
  const other={...source,id:9,name:'other.pdf',path:'C:/other.pdf'};
  vi.mocked(openDocument).mockResolvedValueOnce({status:'opened',document:source}).mockResolvedValueOnce({status:'opened',document:other});
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});
  const openButton=()=>ui.root.findAllByType('button').find(button=>button.children.includes('Open a file'))!;
  await act(async()=>openButton().props.onClick());await act(async()=>openButton().props.onClick());await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  const sourceTab=ui.root.findAllByType('button').find(button=>button.findAllByType('span').some(span=>span.children.includes('source.pdf')))!;
  const otherTab=ui.root.findAllByType('button').find(button=>button.findAllByType('span').some(span=>span.children.includes('other.pdf')))!;
  expect(sourceTab.props.disabled).toBe(true);expect(otherTab.props.disabled).toBe(true);expect(ui.root.findByProps({'aria-label':'Close other.pdf'}).props.disabled).toBe(true);expect(ui.root.findByProps({'aria-label':'Home'}).props.disabled).toBe(true);
  act(()=>sourceTab.props.onClick());expect(ui.root.findByType(Viewer).props.document.id).toBe(9);expect(marksOn(ui,0)).toBe(1);act(()=>ui.unmount());
});

it('keeps marks by page while the person moves through the document and sends them together',async()=>{
  vi.mocked(redactDocument).mockResolvedValue(saved);
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);
  act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  act(()=>ui.root.findByType(Viewer).props.onPage(1));
  expect([marksOn(ui,0),marksOn(ui,1)]).toEqual([1,0]);
  for(let area=0;area<2;area++)act(()=>ui.root.findByType(Viewer).props.onRedactionCreate(1,{x:61.2,y:79.2,width:122.4,height:158.4}));
  act(()=>ui.root.findByType(Viewer).props.onPage(0));expect(marksOn(ui,0)).toBe(1);
  await act(async()=>namedButton(ui,'Review…').props.onClick());await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  expect(vi.mocked(redactDocument).mock.lastCall![0].pages.map(({page,rectangles})=>[page,rectangles.length])).toEqual([[0,1],[1,2]]);act(()=>ui.unmount());
});

it('keeps the panel and its Cancel button while a copy is being written',async()=>{
  let finish!:(value:null)=>void;vi.mocked(redactDocument).mockReturnValue(new Promise(resolve=>{finish=resolve;}));
  let ui!:ReactTestRenderer;act(()=>{ui=create(<App/>);});await open(ui);await launch(ui);act(()=>namedButton(ui,'Draw valid redaction').props.onClick());
  await act(async()=>namedButton(ui,'Review…').props.onClick());await act(async()=>namedButton(ui,'Create redacted copy…').props.onClick());
  for(const key of ['Escape','h'])act(()=>keydown!({key,ctrlKey:false,target:{matches:()=>false}} as unknown as KeyboardEvent));
  expect(ui.root.findAllByProps({'aria-label':'Redact a PDF'})).toHaveLength(1);
  for(const label of ['Select text on page','Pan document'])expect(ui.root.findByProps({'aria-label':label}).props.disabled).toBe(true);
  await act(async()=>finish(null));act(()=>ui.unmount());
});
