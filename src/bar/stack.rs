use crate::icons::{ICON_TERM, vg_icon_layers};
use crate::vg_atlas::svg_rrect;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Dynamic 3-cell composite Top Bar icon stack pool inside the reserved Glyph Protocol block
/// (`U+100100..=U+1003FE`: 255 slots × 3 adjacent 1-cell `fit=stretch` slices).
pub(super) const VG_STACK_FIRST_CP: u32 = 0x100100;
pub(super) const VG_STACK_SLOTS: usize = 255;
pub(super) const MAX_STACK_ICONS: usize = 3;
const VG_STACK_VB_H: u32 = 1450;
/// Subtle blend toward `TILE_BG` (`#181825`) for non-active background icons in a stack
/// so the front active pane icon leads cleanly without transparent internal-layer bleed.
const BACK_ICON_DIM: f64 = 0.28;
const TILE_BG_RGB: (u8, u8, u8) = (0x18, 0x18, 0x25);
const FALLBACK_TERM_HEX: &str = "#7f849c";

/// Ordered 2- or 3-icon stack key (`icons[0]` is front/active pane; `icons[1..len]` cascade right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct StackKey {
    icons: [u32; MAX_STACK_ICONS],
    len: u8,
}

impl StackKey {
    pub fn from_cps(cps: &[u32]) -> Option<Self> {
        let len = cps.len().min(MAX_STACK_ICONS);
        if len < 2 {
            return None;
        }
        let fallback = icon_str_cp(ICON_TERM);
        let mut icons = [0u32; MAX_STACK_ICONS];
        for (slot, &cp) in icons.iter_mut().zip(cps.iter()).take(len) {
            *slot = if vg_icon_layers(cp).is_some() {
                cp
            } else {
                fallback
            };
        }
        Some(Self {
            icons,
            len: len as u8,
        })
    }

    pub fn as_slice(&self) -> &[u32] {
        &self.icons[..usize::from(self.len)]
    }
}

pub(super) fn icon_str_cp(icon: &str) -> u32 {
    icon.chars()
        .next()
        .map(|c| c as u32)
        .unwrap_or(0x100069)
}

pub(super) fn slice_width_for_aspect(cell_aspect: f64) -> u32 {
    let clamped = if cell_aspect.is_finite() {
        cell_aspect.clamp(0.34, 0.72)
    } else {
        0.50
    };
    // Keep vb_w / vb_h strictly below cell_w / cell_h so Kitty always allocates 1 cell per slice.
    ((f64::from(VG_STACK_VB_H) * clamped * 0.985).floor() as u32).max(1)
}

#[derive(Debug)]
struct SlotEntry {
    key: StackKey,
    last_used_gen: u64,
}

/// On-demand LRU cache mapping multi-pane icon stacks to 3 adjacent 1-cell `fmt=vg` codepoints.
#[derive(Debug)]
pub(super) struct IconStackCache {
    slice_w: u32,
    by_key: HashMap<StackKey, usize>,
    slots: Vec<Option<SlotEntry>>,
    generation: u64,
    pending_apc: String,
}

impl Default for IconStackCache {
    fn default() -> Self {
        Self::new(0.50)
    }
}

impl IconStackCache {
    pub fn new(cell_aspect: f64) -> Self {
        Self {
            slice_w: slice_width_for_aspect(cell_aspect),
            by_key: HashMap::new(),
            slots: (0..VG_STACK_SLOTS).map(|_| None).collect(),
            generation: 0,
            pending_apc: String::new(),
        }
    }

    pub fn set_cell_aspect(&mut self, cell_aspect: f64) -> bool {
        let next_w = slice_width_for_aspect(cell_aspect);
        if next_w == self.slice_w {
            return false;
        }
        self.slice_w = next_w;
        self.by_key.clear();
        for slot in &mut self.slots {
            *slot = None;
        }
        self.pending_apc.clear();
        true
    }

    pub fn begin_frame(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Resolve (and register if unseen) a 3-cell composite glyph triple for `key`.
    pub fn resolve(&mut self, key: StackKey) -> [char; 3] {
        if let Some(&slot_idx) = self.by_key.get(&key) {
            if let Some(entry) = &mut self.slots[slot_idx] {
                entry.last_used_gen = self.generation;
            }
            return slot_chars(slot_idx);
        }

        let slot_idx = self.allocate_slot();
        if let Some(prev) = self.slots[slot_idx].take() {
            self.by_key.remove(&prev.key);
        }
        append_stack_apc(&mut self.pending_apc, slot_base_cp(slot_idx), key, self.slice_w);
        self.slots[slot_idx] = Some(SlotEntry {
            key,
            last_used_gen: self.generation,
        });
        self.by_key.insert(key, slot_idx);
        slot_chars(slot_idx)
    }

    /// Pure lookup for rendering after `prepare` has registered every active tab's stack.
    pub fn get(&self, key: StackKey) -> Option<[char; 3]> {
        self.by_key.get(&key).map(|&slot_idx| slot_chars(slot_idx))
    }

    pub fn take_pending_apc(&mut self) -> String {
        std::mem::take(&mut self.pending_apc)
    }

    fn allocate_slot(&self) -> usize {
        if let Some(free) = self.slots.iter().position(Option::is_none) {
            return free;
        }
        self.slots
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| entry.as_ref().map_or(0, |e| e.last_used_gen))
            .map_or(0, |(idx, _)| idx)
    }
}

fn slot_base_cp(slot_idx: usize) -> u32 {
    VG_STACK_FIRST_CP + (slot_idx as u32) * 3
}

fn slot_chars(slot_idx: usize) -> [char; 3] {
    let base = slot_base_cp(slot_idx);
    [
        char::from_u32(base).unwrap_or(' '),
        char::from_u32(base + 1).unwrap_or(' '),
        char::from_u32(base + 2).unwrap_or(' '),
    ]
}

fn fmt_num(out: &mut String, value: f64) {
    let rounded = if value.abs() < 5e-5 { 0.0 } else { value };
    let mut tmp = format!("{rounded:.4}");
    if tmp.contains('.') {
        while tmp.ends_with('0') {
            tmp.pop();
        }
        if tmp.ends_with('.') {
            tmp.pop();
        }
    }
    if tmp == "-0" {
        out.push('0');
    } else {
        out.push_str(&tmp);
    }
}

fn blend_hex_toward_tile(hex: &str, t: f64) -> Option<String> {
    let bytes = hex.as_bytes();
    if bytes.len() != 6 && bytes.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let inv = 1.0 - t;
    let nr = (f64::from(r) * inv + f64::from(TILE_BG_RGB.0) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let ng = (f64::from(g) * inv + f64::from(TILE_BG_RGB.1) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let nb = (f64::from(b) * inv + f64::from(TILE_BG_RGB.2) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    if bytes.len() == 8 {
        Some(format!("#{nr:02x}{ng:02x}{nb:02x}{}", &hex[6..8]))
    } else {
        Some(format!("#{nr:02x}{ng:02x}{nb:02x}"))
    }
}

fn rewrite_paint_prefix(out: &mut String, prefix: &str, dim: bool) {
    // Monochrome ICON_TERM uses `fg`; pin it to OV1 so cell `fg` remains free for live `body_bg` cutouts.
    let owned;
    let src = if let Some(stripped) = prefix.strip_suffix(",fg") {
        owned = format!("{stripped},{FALLBACK_TERM_HEX}");
        owned.as_str()
    } else {
        prefix
    };
    if !dim {
        out.push_str(src);
        return;
    }
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let rem = &bytes[i + 1..];
            let hex_len = rem.iter().take_while(|b| b.is_ascii_hexdigit()).count();
            let take = if hex_len >= 8 {
                8
            } else if hex_len >= 6 {
                6
            } else {
                0
            };
            if take > 0
                && let Some(blended) = blend_hex_toward_tile(&src[i + 1..i + 1 + take], BACK_ICON_DIM)
            {
                out.push_str(&blended);
                i += 1 + take;
                continue;
            }
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
}

fn append_transformed_icon_layers(
    out: &mut String,
    has_layer: &mut bool,
    cp: u32,
    cx: f64,
    cy: f64,
    size: f64,
    dim: bool,
) {
    let Some(spec) = vg_icon_layers(cp).or_else(|| vg_icon_layers(icon_str_cp(ICON_TERM))) else {
        return;
    };
    // Original brand icon artwork spans 92x92 centered at (50, 72.5) inside vb=0,0,100,145.
    let k = size / 92.0;
    let tx = cx - 50.0 * k;
    let ty = cy - 72.5 * k;

    for layer in spec.split('|') {
        let Some((hdr, path)) = layer.split_once(':') else {
            continue;
        };
        let Some((prefix, mat)) = hdr.rsplit_once(",m ") else {
            continue;
        };
        let mut nums = mat.split_whitespace().filter_map(|s| s.parse::<f64>().ok());
        let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
            nums.next(),
            nums.next(),
            nums.next(),
            nums.next(),
            nums.next(),
            nums.next(),
        ) else {
            continue;
        };
        if *has_layer {
            out.push('|');
        }
        *has_layer = true;
        rewrite_paint_prefix(out, prefix, dim);
        out.push_str(",m ");
        fmt_num(out, k * a);
        out.push(' ');
        fmt_num(out, k * b);
        out.push(' ');
        fmt_num(out, k * c);
        out.push(' ');
        fmt_num(out, k * d);
        out.push(' ');
        fmt_num(out, k * e + tx);
        out.push(' ');
        fmt_num(out, k * f + ty);
        out.push(':');
        out.push_str(path);
    }
}

fn stack_placements(count: usize, total_w: f64) -> (f64, [f64; MAX_STACK_ICONS]) {
    let mut xs = [0.0; MAX_STACK_ICONS];
    if count == 2 {
        let size = 840.0_f64.min(total_w * 0.44);
        let step = size * 0.64;
        xs[0] = (total_w - step) * 0.5;
        xs[1] = xs[0] + step;
        (size, xs)
    } else {
        let size = 780.0_f64.min(total_w * 0.36);
        let step = size * 0.60;
        let mid = total_w * 0.5;
        xs[0] = mid - step;
        xs[1] = mid;
        xs[2] = mid + step;
        (size, xs)
    }
}

fn append_stack_apc(out: &mut String, base_cp: u32, key: StackKey, slice_w: u32) {
    let icons = key.as_slice();
    let count = icons.len();
    let slice_wf = f64::from(slice_w);
    let total_w = slice_wf * 3.0;
    let cy = f64::from(VG_STACK_VB_H) * 0.5;
    let (size, cxs) = stack_placements(count, total_w);
    let tile = size * 1.28;
    let rad = tile * 0.28;

    for slice_idx in 0..3u32 {
        let cp = base_cp + slice_idx;
        let slice_x0 = f64::from(slice_idx) * slice_wf;
        let _ = write!(
            out,
            "\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb=0,0,{slice_w},{VG_STACK_VB_H};fit=stretch;"
        );
        let mut has_layer = false;
        // Paint back-to-front so index 0 (active pane) always renders on top on the left.
        for i in (0..count).rev() {
            let local_cx = cxs[i] - slice_x0;
            let bx = local_cx - tile * 0.5;
            if bx + tile < 0.0 || bx > slice_wf {
                continue;
            }
            let by = cy - tile * 0.5;
            let front = i == 0;
            // Live `body_bg` cutout backdrop via cell `fg`, plus a subtle glass separator rim.
            if has_layer {
                out.push('|');
            }
            has_layer = true;
            let _ = write!(out, "fill=nonzero,fg:{}", svg_rrect(bx, by, tile, tile, rad));
            let (rim_w, rim_col) = if front {
                (18.0, "#cdd6f42e")
            } else {
                (16.0, "#cdd6f414")
            };
            let inset = rim_w * 0.5;
            let _ = write!(
                out,
                "|stroke={rim_w:.0},{rim_col}:{}",
                svg_rrect(
                    bx + inset,
                    by + inset,
                    tile - rim_w,
                    tile - rim_w,
                    (rad - inset).max(0.0)
                )
            );
            append_transformed_icon_layers(out, &mut has_layer, icons[i], local_cx, cy, size, !front);
        }
        if !has_layer {
            out.push_str("fill=nonzero,#00000000:M0 0 H1 V1 H0 Z");
        }
        out.push_str("\x1b\\");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme as T;

    #[test]
    fn generates_valid_three_cell_vg_apc_for_every_embedded_program_icon() {
        let mut cache = IconStackCache::new(0.50);
        let term_cp = icon_str_cp(ICON_TERM);
        // Exercise every single program icon (U+100073..=U+10009B) plus ICON_TERM both in front and back.
        let mut cps = vec![term_cp];
        cps.extend(0x100073u32..=0x10009Bu32);

        for chunk in cps.chunks(3) {
            let mut triple = chunk.to_vec();
            while triple.len() < 3 {
                triple.push(term_cp);
            }
            let key = StackKey::from_cps(&triple).unwrap();
            let chars = cache.resolve(key);
            assert_eq!(chars[1] as u32, chars[0] as u32 + 1);
            assert_eq!(chars[2] as u32, chars[0] as u32 + 2);
            for c in chars {
                assert!(matches!(c as u32, 0x100100..=0x1003FE));
                assert_eq!(T::char_width(c), 1);
                assert!(!T::is_vg_wide_icon(c));
            }
        }

        let apc = cache.take_pending_apc();
        assert!(!apc.is_empty());
        let msgs: Vec<&str> = apc.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        assert_eq!(msgs.len(), cps.len().div_ceil(3) * 3);
        for msg in msgs {
            let body = msg.strip_prefix("\x1b_25a1;r;").unwrap();
            let parts: Vec<&str> = body.split(';').collect();
            assert_eq!(parts.len(), 6, "unexpected APC header parts: {body}");
            assert_eq!(parts[1], "fmt=vg");
            assert_eq!(parts[2], "reply=0");
            assert_eq!(parts[3], "vb=0,0,714,1450");
            assert_eq!(parts[4], "fit=stretch");
            let payload = parts[5];
            assert!(
                payload.bytes().all(|b| (0x20..=0x7E).contains(&b) && b != b';'),
                "invalid bytes in composite vg payload"
            );
            assert!(payload.contains("fill=nonzero,fg:"));
            for layer in payload.split('|') {
                let (hdr, path) = layer.split_once(':').unwrap();
                assert!(
                    hdr.starts_with("fill=") || hdr.starts_with("stroke="),
                    "unexpected layer hdr: {hdr}"
                );
                assert!(path.starts_with('M') || path.starts_with('m'));
                // ICON_TERM's monochrome `fg` must be pinned to fixed hex so only cutout backdrops use `fg`.
                assert!(!hdr.contains(",fg,m "), "unpinned ICON_TERM fg in {hdr}");
            }
        }
    }

    #[test]
    fn lru_cache_reuses_slots_and_resets_on_aspect_change() {
        let mut cache = IconStackCache::new(0.50);
        let k1 = StackKey::from_cps(&[0x100074, 0x100078]).unwrap();
        let k2 = StackKey::from_cps(&[0x100074, 0x100078, 0x10007A]).unwrap();

        cache.begin_frame();
        let c1 = cache.resolve(k1);
        assert!(!cache.take_pending_apc().is_empty());
        // Cache hit emits zero APC bytes.
        assert_eq!(cache.resolve(k1), c1);
        assert!(cache.take_pending_apc().is_empty());

        let c2 = cache.resolve(k2);
        assert_ne!(c1[0], c2[0]);
        assert!(!cache.take_pending_apc().is_empty());

        // Aspect change invalidates cached glyphs and updates slice_w while preserving desired_cells=1 invariant.
        assert!(!cache.set_cell_aspect(0.50));
        assert!(cache.set_cell_aspect(0.42));
        assert!(cache.get(k1).is_none());
        let c1_new = cache.resolve(k1);
        let apc = cache.take_pending_apc();
        assert_eq!(c1_new[0] as u32, VG_STACK_FIRST_CP);
        let expected_w = slice_width_for_aspect(0.42);
        assert!(f64::from(expected_w) / f64::from(VG_STACK_VB_H) < 0.42);
        assert!(apc.contains(&format!("vb=0,0,{expected_w},{VG_STACK_VB_H};fit=stretch;")));
    }
}
