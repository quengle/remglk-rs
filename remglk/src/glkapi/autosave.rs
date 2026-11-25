/*

Glk library autosave (quengle patch)
====================================

The classic glkunix library-state hooks (GLKUNIX_AUTOSAVE_FEATURES), which Bocfel uses to bring its V6 window
layout back after an autorestore. Unlike C RemGlk this doesn't transplant raw objects: it records the window tree,
grid contents and file streams, and rebuilds them with ordinary Glk calls, so every invariant (ids, window streams,
the windows-changed flag GlkOte relies on) is kept by the normal code paths.

Not saved, because the interpreter re-requests or replays them itself: pending input requests, buffer window text
(Bocfel replays its history), graphics window contents (the host replays those), memory and resource streams.

Closing the old objects needs the C ownership rules, so that part lives in remglk_capi's autosave.rs.

*/

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::*;

pub const LIBRARY_STATE_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
pub struct LibraryState {
    pub version: u32,
    root: Option<WindowNode>,
    /** Rock of the window whose stream is current, if the current stream is a window's */
    current_window_rock: Option<u32>,
    streams: Vec<FileStreamState>,
    timer: u32,
}

#[derive(Deserialize, Serialize)]
enum WindowNode {
    Pair {
        method: u32,
        size: u32,
        /** Saved id of the key window */
        key: Option<u32>,
        child1: Box<WindowNode>,
        child2: Box<WindowNode>,
    },
    Leaf {
        id: u32,
        rock: u32,
        wintype: u32,
        grid: Option<GridState>,
    },
}

#[derive(Deserialize, Serialize)]
struct GridState {
    lines: Vec<Vec<(String, u32)>>,
    x: usize,
    y: usize,
}

#[derive(Deserialize, Serialize)]
struct FileStreamState {
    path: String,
    writable: bool,
    binary: bool,
    pos: u32,
    rock: u32,
}

fn wintype_to_u32(wintype: WindowType) -> u32 {
    wintype as u32
}

fn wintype_from_u32(val: u32) -> WindowType {
    match val {
        3 => WindowType::Buffer,
        4 => WindowType::Grid,
        5 => WindowType::Graphics,
        _ => WindowType::Blank,
    }
}

/** What restoring created; the C layer gives each one the reference a C caller would hold */
pub struct RestoredObjects {
    pub windows: Vec<GlkWindowShared>,
    pub streams: Vec<GlkStreamShared>,
}

impl<S> GlkApi<S>
where S: Default + GlkSystem {
    pub fn autosave_library_state(&self, omit: Option<&GlkStreamShared>) -> LibraryState {
        let root = self.root_window.as_ref().map(|weak| save_window(&Into::<GlkWindowShared>::into(weak)));

        let current_window_rock = self.current_stream.as_ref().and_then(|current| {
            self.windows.iter().find_map(|win| {
                let win = lock!(win);
                if win.str.as_ptr() == current.as_ptr() {Some(win.rock)} else {None}
            })
        });

        let streams = self.streams.iter().filter(|str| omit.map_or(true, |omit| **str != *omit)).filter_map(|str_glkobj| {
            let mut str = lock!(str_glkobj);
            let rock = str.rock;
            // an interpreter finds its streams again by rock; rock 0 ones (e.g. the save being written) can't be
            if rock == 0 {
                return None;
            }
            let (path, writable, binary) = str.autosave_file()?;
            let pos = GlkApi::<S>::glk_stream_get_position(&mut str);
            Some(FileStreamState {path, writable, binary, pos, rock})
        }).collect();

        LibraryState {
            version: LIBRARY_STATE_VERSION,
            root,
            current_window_rock,
            streams,
            timer: self.timer.interval,
        }
    }

    /** A window that isn't a pair, for closing one by one (closing a pair would drop children the C side still owns) */
    pub fn autosave_any_leaf_window(&self) -> Option<*const std::sync::Mutex<GlkObjectMetadata<GlkWindow>>> {
        self.windows.iter().find(|win| !matches!(lock!(win).data, WindowData::Pair(_))).map(|win| win.as_ptr())
    }

    /** A stream the saved state will recreate: rock 0 ones aren't saved (see autosave_library_state), so closing them
        would leave the interpreter holding dead streams it opened itself (Bocfel's story file) */
    pub fn autosave_any_stream(&self) -> Option<*const std::sync::Mutex<GlkObjectMetadata<GlkStream>>> {
        self.streams.iter().find(|str| lock!(str).rock != 0).map(|str| str.as_ptr())
    }

    /** Rebuild from a saved state. Expects no windows or non-window streams to be open */
    pub fn autosave_rebuild(&mut self, state: &LibraryState) -> Result<RestoredObjects, ()> {
        let mut restored = RestoredObjects {windows: vec![], streams: vec![]};
        let mut by_id: HashMap<u32, GlkWindowShared> = HashMap::new();
        let mut pairs: Vec<(GlkWindowShared, u32, u32, Option<u32>)> = vec![];

        if let Some(root) = &state.root {
            self.autosave_build(root, None, 0, 0, &mut by_id, &mut pairs, &mut restored)?;
        }

        // glk_window_open always keys a pair on the new window; put the saved keys and sizes back
        for (pair, method, size, key) in &pairs {
            let key = key.and_then(|id| by_id.get(&id)).cloned();
            self.glk_window_set_arrangement(pair, *method, *size, key.as_ref()).map_err(|_| ())?;
        }

        // grids last: the arrangement pass can resize them
        if let Some(root) = &state.root {
            restore_grids(root, &by_id);
        }

        for saved in &state.streams {
            let usage = if saved.binary {fileusage_BinaryMode} else {fileusage_TextMode} | fileusage_Data;
            let fileref = GlkFileRef::new(saved.path.clone(), usage);
            let mode = if saved.writable {FileMode::WriteAppend} else {FileMode::Read};
            let opened = self.glk_stream_open_file(&fileref, mode, saved.rock).map_err(|_| ())?;
            if let Some(str) = opened {
                // the interpreter re-attaches its resource map from the restored streams, but only if a map is set.
                // the first read-only stream that parses as a blorb is the one
                if !saved.writable && self.blorb.is_none() {
                    let _ = self.giblorb_set_resource_map(str.clone());
                }
                GlkApi::<S>::glk_stream_set_position(&mut lock!(str), saved.pos as i32, SeekMode::Start);
                restored.streams.push(str);
            }
        }

        if let Some(rock) = state.current_window_rock {
            let win = restored.windows.iter().find(|win| lock!(win).rock == rock).cloned();
            self.glk_set_window(win.as_ref());
        }

        self.glk_request_timer_events(state.timer);

        Ok(restored)
    }

    #[allow(clippy::too_many_arguments)]
    fn autosave_build(&mut self, node: &WindowNode, split: Option<&GlkWindowShared>, method: u32, size: u32,
        by_id: &mut HashMap<u32, GlkWindowShared>, pairs: &mut Vec<(GlkWindowShared, u32, u32, Option<u32>)>,
        restored: &mut RestoredObjects) -> Result<GlkWindowShared, ()>
    {
        match node {
            WindowNode::Leaf {id, rock, wintype, ..} => {
                let win = self.glk_window_open(split, method, size, wintype_from_u32(*wintype), *rock).map_err(|_| ())?;
                by_id.insert(*id, win.clone());
                restored.windows.push(win.clone());
                Ok(win)
            },
            WindowNode::Pair {method: pair_method, size: pair_size, key, child1, child2} => {
                // child1 takes the place we were asked to fill; splitting it recreates this pair, whose child1 it
                // stays and whose child2 is the first window of the other subtree. glk_window_open puts the new
                // window on the method's side of the split one, which is how the pair was made originally
                let first = self.autosave_build(child1, split, method, size, by_id, pairs, restored)?;
                self.autosave_build(child2, Some(&first), *pair_method, *pair_size, by_id, pairs, restored)?;
                let pair = GlkApi::<S>::glk_window_get_parent(&lock!(first)).expect("split window has a parent");
                pairs.push((pair.clone(), *pair_method, *pair_size, *key));
                Ok(pair)
            },
        }
    }
}

fn save_window(win_glkobj: &GlkWindowShared) -> WindowNode {
    let win = lock!(win_glkobj);
    match &win.data {
        WindowData::Pair(pair) => {
            let division = if pair.fixed {winmethod_Fixed} else {winmethod_Proportional};
            // PairWindow.border is true when the NoBorder bit was set (see PairWindow::new)
            let border = if pair.border {winmethod_BorderMask} else {0};
            let key = pair.key.upgrade().map(|key| lock!(key).id);
            let child1 = Into::<GlkWindowShared>::into(&pair.child1);
            let child2 = Into::<GlkWindowShared>::into(&pair.child2);
            WindowNode::Pair {
                method: pair.dir | division | border,
                size: pair.size,
                key,
                child1: Box::new(save_window(&child1)),
                child2: Box::new(save_window(&child2)),
            }
        },
        data => {
            let grid = if let WindowData::Grid(grid) = data {
                let (lines, x, y) = grid.autosave_export();
                Some(GridState {lines, x, y})
            } else {None};
            WindowNode::Leaf {id: win.id, rock: win.rock, wintype: wintype_to_u32(win.wintype), grid}
        },
    }
}

fn restore_grids(node: &WindowNode, by_id: &HashMap<u32, GlkWindowShared>) {
    match node {
        WindowNode::Pair {child1, child2, ..} => {
            restore_grids(child1, by_id);
            restore_grids(child2, by_id);
        },
        WindowNode::Leaf {id, grid: Some(grid), ..} => {
            if let Some(win) = by_id.get(id) {
                if let WindowData::Grid(data) = &mut lock!(win).data {
                    data.autosave_import(&grid.lines, grid.x, grid.y);
                }
            }
        },
        _ => {},
    }
}
