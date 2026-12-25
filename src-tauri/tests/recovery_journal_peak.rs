//! SM7 J3: peak heap while decoding a record at the cap, and while refusing a hostile frame built to amplify
//! memory. A counting allocator sees every allocation in this binary, so it holds only this one test.
#[path = "../src/recovery_journal.rs"]
mod recovery_journal;
use recovery_journal::*;
use sha2::{Digest, Sha256};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() { let now = CURRENT.fetch_add(layout.size(), Ordering::SeqCst) + layout.size(); PEAK.fetch_max(now, Ordering::SeqCst); }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) { unsafe { System.dealloc(pointer, layout) }; CURRENT.fetch_sub(layout.size(), Ordering::SeqCst); }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

const MIB: usize = 1024 * 1024;
const BUDGET: usize = 128 * MIB;

fn identity() -> SourceIdentity { SourceIdentity { bytes: 4096, sha256: [0x5a; 32] } }

/// Peak heap above what was live before `work`, in bytes.
fn peak_during(work: impl FnOnce()) -> usize {
    let base = CURRENT.load(Ordering::SeqCst);
    PEAK.store(base, Ordering::SeqCst);
    work();
    PEAK.load(Ordering::SeqCst) - base
}

fn signed(payload: &[u8], version: u16) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(payload.len() + 110);
    bytes.extend_from_slice(b"SMACREC\0");
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&3u64.to_le_bytes());
    bytes.extend_from_slice(&2u64.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&65_536u32.to_le_bytes());
    bytes.extend_from_slice(&identity().bytes.to_le_bytes());
    bytes.extend_from_slice(&identity().sha256);
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(payload);
    let digest = Sha256::digest(&bytes);
    bytes.extend_from_slice(&digest);
    bytes
}

#[test]
fn decode_peak_stays_under_128_mib_at_the_cap_and_for_hostile_frames() {
    let strokes = MAX_RECORD_POINTS / MAX_DRAWING_POINTS;
    let drawings = (0..strokes as u64).map(|n| RecoveryDrawing {
        id: format!("00000000-0000-4000-8000-{:012x}", n + 1),
        strokes: vec![PointBlob((0..MAX_DRAWING_POINTS).map(|index| (index as f32 * 0.001 + 1.0, 700.123_45 - index as f32 * 0.002)).collect())],
        width: 2.0, color: [0.0, 0.0, 0.0], opacity: 1.0, created: "D:20261205120000Z".into(), modified: "D:20261205120000Z".into(),
    }).collect();
    let record = RecoveryRecord { active: true, generation: 3, revision: 2, current_page: 0, source_pages: 1, source: identity(), edit_state: RecoveryEditState { pages: vec![RecoveryPage { source: 0, drawings, ..Default::default() }], ..Default::default() } };
    let mut record = record;
    let frame = encode_recovery(&record).unwrap();
    // The same with the largest signatures beside the drawings: 16 full drawings and 4 pictures of 1 MiB.
    let mark = |index: usize, kind| RecoveryMark { id: format!("00000000-0000-4000-9000-{index:012x}"), rect: RecoveryRect { left: 1.0, bottom: 1.0, right: 50.0, top: 50.0 }, turns: 0, color: [0.0; 3], kind };
    let content = MarkContent {
        pages: vec![MarkedPage { source: 0, items: (0..16).map(|index| mark(index, RecoveryMarkKind::SignatureDrawing(index as u32))).chain((0..4).map(|index| mark(16 + index, RecoveryMarkKind::SignaturePicture(index as u32)))).collect() }],
        drawings: (0..16).map(|_| MarkDrawing { strokes: vec![vec![(0.5, 0.25); MAX_SIGNATURE_POINTS]], width: 1.0 }).collect(),
        pictures: (0..4).map(|_| MarkPicture { width: 1_000, height: 1_000, rgb: vec![7; MAX_PICTURE_BYTES], alpha: None }).collect(),
    };
    record.edit_state.marks = Some(RecoveryMarks::seal(content, identity()).unwrap());
    let marked = encode_recovery(&record).unwrap();
    drop(record);
    let mut decoded_ok = false;
    let with_marks = peak_during(|| { decoded_ok = decode_recovery(&marked, identity(), None, 0).is_ok(); });
    assert!(decoded_ok);
    eprintln!("journal decode with marks at the cap: frame {:.1} MiB, peak heap {:.1} MiB above the frame", marked.len() as f64 / MIB as f64, with_marks as f64 / MIB as f64);
    assert!(marked.len() + with_marks < BUDGET, "frame plus decode peak {} bytes with marks", marked.len() + with_marks);
    drop(marked);
    let mut decoded_ok = false;
    let at_cap = peak_during(|| { decoded_ok = decode_recovery(&frame, identity(), None, 0).is_ok(); });
    assert!(decoded_ok);
    eprintln!("journal decode at the cap: frame {:.1} MiB, peak heap {:.1} MiB above the frame", frame.len() as f64 / MIB as f64, at_cap as f64 / MIB as f64);
    assert!(frame.len() + at_cap < BUDGET, "frame plus decode peak {} bytes", frame.len() + at_cap);
    drop(frame);

    // Hostile: a 32 MiB frame of empty pages, quads and strokes. Each list is refused at its cap while parsing.
    let page = br#"{"source":0,"turns":0,"crop":null,"annotations":[]},"#;
    let hostile_pages = { let mut payload = b"{\"pages\":[".to_vec(); while payload.len() + page.len() < 32 * MIB - 200 { payload.extend_from_slice(page); } payload.pop(); payload.extend_from_slice(b"]}"); payload };
    let stroke = br#""AAAAAAAAAAA=","#;
    let hostile_strokes = { let mut payload = br#"{"pages":[{"source":0,"turns":0,"crop":null,"annotations":[],"drawings":[{"id":"00000000-0000-4000-8000-000000000001","strokes":["#.to_vec(); while payload.len() + stroke.len() < 32 * MIB - 300 { payload.extend_from_slice(stroke); } payload.pop(); payload.extend_from_slice(br#"],"width":1.0,"color":[0.0,0.0,0.0],"opacity":1.0,"created":"D:20261205120000Z","modified":"D:20261205120000Z"}]}]}"#); payload };
    // SM7 P2-1 on 38ad467: many drawings, each holding a full list of strokes, so no single list passes its cap
    // and only the frame bounds the total. Empty strokes are refused at the first one; one-point strokes parse.
    let many = |stroke: &[u8]| {
        let mut payload = b"{\"pages\":[".to_vec();
        let (mut source, mut drawings, mut done) = (0u32, 0usize, false);
        while !done {
            if source > 0 { payload.push(b','); }
            payload.extend_from_slice(format!(r#"{{"source":{source},"turns":0,"crop":null,"annotations":[],"drawings":["#).as_bytes());
            for index in 0..1_000 {
                if payload.len() + 1_024 * stroke.len() + 400 > 32 * MIB - 400 { done = true; break; }
                if index > 0 { payload.push(b','); }
                payload.extend_from_slice(format!(r#"{{"id":"00000000-0000-4000-8000-{drawings:012x}","strokes":["#).as_bytes());
                for at in 0..1_024 { if at > 0 { payload.push(b','); } payload.extend_from_slice(stroke); }
                payload.extend_from_slice(br#"],"width":1.0,"color":[0.0,0.0,0.0],"opacity":1.0,"created":"D:20261205120000Z","modified":"D:20261205120000Z"}"#);
                drawings += 1;
            }
            payload.extend_from_slice(b"]}");
            source += 1;
        }
        payload.extend_from_slice(b"]}");
        payload
    };
    let many_empty = many(br#""""#);
    let many_points = many(br#""AAAAAAAAAAA=""#);
    for (name, payload, version) in [("pages", hostile_pages, 2u16), ("strokes", hostile_strokes, 4u16), ("many drawings x empty strokes", many_empty, 4u16), ("many drawings x one-point strokes", many_points, 4u16)] {
        let frame = signed(&payload, version);
        drop(payload);
        let mut refused = false;
        let peak = peak_during(|| { refused = decode_recovery(&frame, identity(), None, 0).is_err(); });
        assert!(refused, "{name}");
        eprintln!("journal decode, hostile {name}: frame {:.1} MiB, peak heap {:.1} MiB above the frame", frame.len() as f64 / MIB as f64, peak as f64 / MIB as f64);
        assert!(frame.len() + peak < BUDGET, "{name}: {} bytes", frame.len() + peak);
    }
}
