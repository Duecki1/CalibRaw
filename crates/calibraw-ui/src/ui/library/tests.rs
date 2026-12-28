use super::*;
use std::path::PathBuf;

fn test_asset(path: impl Into<PathBuf>) -> LibraryAsset {
    LibraryAsset::from_desktop_photo(PhotoFile::original(path), 42, 123, Some([6000, 4000]))
}

#[test]
fn thumbnail_background_progress_is_generation_scoped_and_deduplicated() {
    let first = test_asset("one.CR3").id;
    let second = test_asset("two.NEF").id;
    let mut progress = ThumbnailBackgroundProgress::default();
    progress.begin(12, 2);
    progress.record_completion(11, first.clone());
    progress.record_completion(12, first.clone());
    progress.record_completion(12, first);

    assert_eq!(
        progress.snapshot(false),
        Some(ThumbnailProgress {
            stage: ThumbnailStage::Previews,
            completed: 1,
            total: 2,
            paused: false,
        })
    );

    progress.record_completion(12, second);
    assert_eq!(progress.snapshot(false), None);
}

/// A display request sent while the background pass loads its photo is
/// answered by that load, also when the only worker reads the request after
/// the load finished; a request sent once the load was received loads the
/// photo again.
#[test]
fn a_display_request_is_answered_by_a_load_that_finished_after_it() {
    let generation = 1;
    let first = test_asset("one.CR3");
    let second = test_asset("two.NEF");
    let (event_sender, events) = mpsc::sync_channel(8);
    let (request_sender, request_receiver) = mpsc::sync_channel(8);
    let (started_sender, started) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel::<()>();
    let release_receiver = Mutex::new(release_receiver);
    let loads = Arc::new(Mutex::new(HashMap::<LibraryAssetId, u32>::new()));
    let worker_loads = Arc::clone(&loads);
    let held = first.id.clone();
    let worker = ThumbnailWorker {
        assets: vec![first.clone(), second.clone()],
        warning_count: 0,
        truncated: false,
        generation,
        cancellation: Arc::new(AtomicU64::new(generation)),
        decoding_paused: Arc::new(AtomicBool::new(false)),
        decode_gate: Arc::new(RwLock::new(())),
        event_sender,
        request_receiver,
        repaint: egui::Context::default(),
    };
    let pool = std::thread::spawn(move || {
        let load: ThumbnailLoader = Arc::new(move |asset: &LibraryAsset| {
            let count = {
                let mut loads = worker_loads.lock().unwrap();
                let count = loads.entry(asset.id.clone()).or_default();
                *count += 1;
                *count
            };
            // The background pass's load of the first photo lasts until the
            // display request for it is sent.
            if asset.id == held && count == 1 {
                started_sender.send(()).unwrap();
                release_receiver.lock().unwrap().recv().unwrap();
            }
            Err("no preview".to_owned())
        });
        run_thumbnail_workers(worker, 1, load);
    });
    let next_thumbnail = || loop {
        match events.recv_timeout(Duration::from_secs(10)).unwrap() {
            ScanEvent::Thumbnail {
                asset_id,
                display_priority,
                load,
                ..
            } => break (asset_id, display_priority, load),
            _ => continue,
        }
    };
    let display_request = |loads_received| ThumbnailRequest {
        generation,
        asset_id: first.id.clone(),
        display_priority: true,
        loads_received,
    };

    started.recv().unwrap();
    request_sender.send(display_request(0)).unwrap();
    release.send(()).unwrap();
    assert_eq!(next_thumbnail(), (first.id.clone(), false, 1));
    assert_eq!(next_thumbnail(), (second.id.clone(), false, 1));

    request_sender.send(display_request(1)).unwrap();
    assert_eq!(next_thumbnail(), (first.id.clone(), true, 2));
    drop(request_sender);
    pool.join().unwrap();
    let loads = loads.lock().unwrap();
    assert_eq!(loads.get(&first.id), Some(&2));
    assert_eq!(loads.get(&second.id), Some(&1));
}
