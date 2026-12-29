use crate::icons::{
    ICON_PROG_TERM, REX_DOT_CUT_R, REX_DOT_CX, REX_DOT_CY, REX_DOT_R, append_rex_mark_layers,
    append_rex_unseen_dot_fill_layers, blend_hex_toward, is_rex_capsule_cp, rex_capsule_spec,
    svg_circle,
};
use crate::vg_atlas::svg_rrect;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Dynamic Top Bar Rex 5:4 capsule icon pool inside the reserved Glyph Protocol block
/// (`U+100100..=U+1003FB`, 764 codepoints partitioned into 3 per-width LRU buckets):
/// - 1-pane solo capsules (`2` cells): `U+100100..=U+10017F` (64 slots × 2 cells)
/// - 2-pane capsule stacks (`4` cells): `U+100180..=U+10027F` (64 slots × 4 cells)
/// - 3-pane capsule stacks (`5` cells): `U+100280..=U+1003FB` (76 slots × 5 cells)
pub(super) const VG_STACK_1P_BASE: u32 = 0x100100;
pub(super) const VG_STACK_2P_BASE: u32 = 0x100180;
pub(super) const VG_STACK_3P_BASE: u32 = 0x100280;
const VG_STACK_1P_SLOTS: usize = 64;
const VG_STACK_2P_SLOTS: usize = 64;
const VG_STACK_3P_SLOTS: usize = 76;
pub(super) const MAX_STACK_ICONS: usize = 3;
pub(super) const MAX_STACK_CELLS: usize = 5;
const VG_STACK_VB_H: u32 = 1450;

// Authentic Rex 5:4 (`30×24` = 1.25) capsule deck with medium-open centered spacing & step-down depth.
const CAPSULE_AR: f64 = 1.25;
const CAPSULE_H_FRAC: f64 = 0.90;
const SPAN_FILL_FRAC: f64 = 0.96;
const STEP_2P_FRAC: f64 = 0.68; // 68% peek / 32% overlap in 4 cells
const STEP_3P_FRAC: f64 = 0.64; // 64% peek / 36% overlap in 5 cells
const DEPTH_SCALES: [f64; MAX_STACK_ICONS] = [1.0, 0.91, 0.83];
const DEPTH_DIMS: [f64; MAX_STACK_ICONS] = [0.0, 0.08, 0.16];
const DEPTH_DARK_RGB: (u8, u8, u8) = (0x0d, 0x0f, 0x17);
const HALO_PAD_FRAC: f64 = 0.085;
const HALO_RADIUS_FRAC: f64 = 0.28;
/// Horizontal clamp margin for off-screen capsule rect edges inside each 1-cell slice:
/// `vb_size = 1450`, so `[-1000, slice_w + 1000]` stays strictly inside Kitty's
/// `[-1450, slice_w + 1450]` coordinate limit while keeping off-screen corners invisible.
const SLICE_CLAMP_PAD: f64 = 1000.0;

/// Ordered 1-, 2-, or 3-icon Rex capsule key (`icons[0]` is front/active pane; `icons[1..len]` cascade right),
/// with optional Rex Signature Blue top-right corner cutout dot on the front capsule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct StackKey {
    icons: [u32; MAX_STACK_ICONS],
    len: u8,
    unseen: bool,
}

impl StackKey {
    pub fn from_cps(cps: &[u32], unseen: bool) -> Option<Self> {
        let len = cps.len().min(MAX_STACK_ICONS);
        if len == 0 {
            return None;
        }
        let fallback = icon_str_cp(ICON_PROG_TERM);
        let mut icons = [0u32; MAX_STACK_ICONS];
        for (slot, &cp) in icons.iter_mut().zip(cps.iter()).take(len) {
            *slot = if is_rex_capsule_cp(cp) { cp } else { fallback };
        }
        Some(Self {
            icons,
            len: len as u8,
            unseen,
        })
    }

    pub fn as_slice(&self) -> &[u32] {
        &self.icons[..usize::from(self.len)]
    }

    pub fn cells(&self) -> usize {
        match self.len {
            1 => 2,
            2 => 4,
            _ => 5,
        }
    }
}

/// Resolved 2-, 4-, or 5-cell composite glyph sequence for a Top Bar Rex capsule cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StackGlyphs {
    chars: [char; MAX_STACK_CELLS],
    len: u8,
}

impl StackGlyphs {
    fn from_base(base_cp: u32, cells: usize) -> Self {
        let len = cells.min(MAX_STACK_CELLS);
        let mut chars = [' '; MAX_STACK_CELLS];
        for (i, ch) in chars.iter_mut().enumerate().take(len) {
            *ch = char::from_u32(base_cp + i as u32).unwrap_or(' ');
        }
        Self {
            chars,
            len: len as u8,
        }
    }

    pub fn as_slice(&self) -> &[char] {
        &self.chars[..usize::from(self.len)]
    }

    pub fn to_padded_string(self) -> String {
        let mut out = String::with_capacity(usize::from(self.len) * 4 + 1);
        for &c in self.as_slice() {
            out.push(c);
        }
        out.push(' ');
        out
    }
}

pub(super) fn icon_str_cp(icon: &str) -> u32 {
    icon.chars()
        .next()
        .map(|c| c as u32)
        .unwrap_or(0x1000EF)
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

#[derive(Debug)]
struct StackBucket {
    base_cp: u32,
    cells: usize,
    by_key: HashMap<StackKey, usize>,
    slots: Vec<Option<SlotEntry>>,
}

impl StackBucket {
    fn new(base_cp: u32, cells: usize, capacity: usize) -> Self {
        Self {
            base_cp,
            cells,
            by_key: HashMap::new(),
            slots: (0..capacity).map(|_| None).collect(),
        }
    }

    fn clear(&mut self) {
        self.by_key.clear();
        for slot in &mut self.slots {
            *slot = None;
        }
    }

    fn slot_base_cp(&self, slot_idx: usize) -> u32 {
        self.base_cp + (slot_idx * self.cells) as u32
    }

    fn slot_glyphs(&self, slot_idx: usize) -> StackGlyphs {
        StackGlyphs::from_base(self.slot_base_cp(slot_idx), self.cells)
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

/// On-demand per-width LRU cache mapping 1-, 2-, or 3-pane icon stacks to 2-, 4-, or 5-cell
/// `fmt=vg` Rex 5:4 capsule glyph sequences.
#[derive(Debug)]
pub(super) struct IconStackCache {
    slice_w: u32,
    buckets: [StackBucket; MAX_STACK_ICONS],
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
            buckets: [
                StackBucket::new(VG_STACK_1P_BASE, 2, VG_STACK_1P_SLOTS),
                StackBucket::new(VG_STACK_2P_BASE, 4, VG_STACK_2P_SLOTS),
                StackBucket::new(VG_STACK_3P_BASE, 5, VG_STACK_3P_SLOTS),
            ],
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
        for bucket in &mut self.buckets {
            bucket.clear();
        }
        self.pending_apc.clear();
        true
    }

    pub fn begin_frame(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Resolve (and register if unseen) a 2-, 4-, or 5-cell Rex capsule sequence for `key`.
    pub fn resolve(&mut self, key: StackKey) -> StackGlyphs {
        let bucket = &mut self.buckets[usize::from(key.len) - 1];
        if let Some(&slot_idx) = bucket.by_key.get(&key) {
            if let Some(entry) = &mut bucket.slots[slot_idx] {
                entry.last_used_gen = self.generation;
            }
            return bucket.slot_glyphs(slot_idx);
        }

        let slot_idx = bucket.allocate_slot();
        if let Some(prev) = bucket.slots[slot_idx].take() {
            bucket.by_key.remove(&prev.key);
        }
        append_stack_apc(
            &mut self.pending_apc,
            bucket.slot_base_cp(slot_idx),
            key,
            self.slice_w,
        );
        bucket.slots[slot_idx] = Some(SlotEntry {
            key,
            last_used_gen: self.generation,
        });
        bucket.by_key.insert(key, slot_idx);
        bucket.slot_glyphs(slot_idx)
    }

    /// Pure lookup for rendering after `prepare` has registered every active tab's capsules.
    pub fn get(&self, key: StackKey) -> Option<StackGlyphs> {
        let bucket = &self.buckets[usize::from(key.len) - 1];
        bucket
            .by_key
            .get(&key)
            .map(|&slot_idx| bucket.slot_glyphs(slot_idx))
    }

    pub fn take_pending_apc(&mut self) -> String {
        std::mem::take(&mut self.pending_apc)
    }
}

struct DeckLayout {
    base_w: f64,
    base_h: f64,
    cxs: [f64; MAX_STACK_ICONS],
}

fn deck_layout(count: usize, total_w: f64) -> DeckLayout {
    let target_h = f64::from(VG_STACK_VB_H) * CAPSULE_H_FRAC;
    let mut cxs = [0.0; MAX_STACK_ICONS];
    if count <= 1 {
        let max_w = total_w * SPAN_FILL_FRAC;
        let base_h = target_h.min(max_w / CAPSULE_AR);
        let base_w = base_h * CAPSULE_AR;
        cxs[0] = total_w * 0.5;
        DeckLayout {
            base_w,
            base_h,
            cxs,
        }
    } else {
        let n = count.min(MAX_STACK_ICONS);
        let step_frac = if n == 2 { STEP_2P_FRAC } else { STEP_3P_FRAC };
        let max_w = (total_w * SPAN_FILL_FRAC) / (1.0 + (n - 1) as f64 * step_frac);
        let base_h = target_h.min(max_w / CAPSULE_AR);
        let base_w = base_h * CAPSULE_AR;
        let step = base_w * step_frac;
        let span = base_w + (n - 1) as f64 * step;
        let start_cx = (total_w - span) * 0.5 + base_w * 0.5;
        for (i, cx) in cxs.iter_mut().enumerate().take(n) {
            *cx = start_cx + i as f64 * step;
        }
        DeckLayout {
            base_w,
            base_h,
            cxs,
        }
    }
}

fn clamped_rrect(x0: f64, y0: f64, w: f64, h: f64, rad: f64, slice_wf: f64) -> String {
    let cx0 = x0.max(-SLICE_CLAMP_PAD);
    let cx1 = (x0 + w).min(slice_wf + SLICE_CLAMP_PAD);
    svg_rrect(cx0, y0, (cx1 - cx0).max(1.0), h, rad)
}

fn append_stack_apc(out: &mut String, base_cp: u32, key: StackKey, slice_w: u32) {
    let icons = key.as_slice();
    let count = icons.len();
    let cells = key.cells();
    let slice_wf = f64::from(slice_w);
    let total_w = slice_wf * cells as f64;
    let cy = f64::from(VG_STACK_VB_H) * 0.5;
    let layout = deck_layout(count, total_w);

    for slice_idx in 0..cells as u32 {
        let cp = base_cp + slice_idx;
        let slice_x0 = f64::from(slice_idx) * slice_wf;
        let _ = write!(
            out,
            "\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb=0,0,{slice_w},{VG_STACK_VB_H};fit=stretch;"
        );
        let mut has_layer = false;
        // Paint back-to-front so index 0 (active pane) always leads on the left at full 100% scale.
        // Overlap halos and the corner unseen dot notch use true alpha=0 `clip=N,evenodd` cutouts
        // so capsules composite cleanly onto transparent (Chrome Seamless) or tinted tab surfaces.
        for i in (0..count).rev() {
            let depth_scale = if count > 1 { DEPTH_SCALES[i] } else { 1.0 };
            let dim = if count > 1 { DEPTH_DIMS[i] } else { 0.0 };
            let h = layout.base_h * depth_scale;
            let w = layout.base_w * depth_scale;
            let scale = h / 24.0;
            let local_cx = layout.cxs[i] - slice_x0;
            let x0 = local_cx - w * 0.5;
            let y0 = cy - h * 0.5;

            // Inner 30×24 Rex capsule body rect: x=1.2..28.8 (27.6), y=1.2..22.8 (21.6), r=6.0.
            let bx = x0 + 1.2 * scale;
            let by = y0 + 1.2 * scale;
            let bw = 27.6 * scale;
            let bh = 21.6 * scale;
            let rad = 6.0 * scale;

            let mut cap_buf = String::with_capacity(512);
            let mut has_cap_layer = false;
            let mut cap_layers = 0usize;

            let spec = rex_capsule_spec(icons[i]);
            if bx + bw > 0.0 && bx < slice_wf {
                let top = if dim > 0.0 {
                    blend_hex_toward(spec.top, DEPTH_DARK_RGB, dim)
                        .unwrap_or_else(|| spec.top.to_owned())
                } else {
                    spec.top.to_owned()
                };
                let bot = if dim > 0.0 {
                    blend_hex_toward(spec.bot, DEPTH_DARK_RGB, dim)
                        .unwrap_or_else(|| spec.bot.to_owned())
                } else {
                    spec.bot.to_owned()
                };
                let bevel = if spec.light { "#ffffff90" } else { "#ffffff36" };
                let rim = if spec.light { "#ffffffaa" } else { "#ffffff24" };
                let body_rect = clamped_rrect(bx, by, bw, bh, rad, slice_wf);
                let by1 = by + bh;
                let bevel_y1 = by + bh * 0.45;
                has_cap_layer = true;
                let _ = write!(
                    cap_buf,
                    "fill=nonzero,lin(0 {by:.1} 0 {by1:.1} / 0 {top} / 1 {bot}):{body_rect}|fill=nonzero,lin(0 {by:.1} 0 {bevel_y1:.1} / 0 {bevel} / 1 #ffffff00):{body_rect}"
                );
                let rim_inset = 0.55 * scale;
                let rim_w = (0.9 * scale).max(1.0);
                let rim_rect = clamped_rrect(
                    bx + rim_inset,
                    by + rim_inset,
                    bw - rim_inset * 2.0,
                    bh - rim_inset * 2.0,
                    (rad - 0.45 * scale).max(0.0),
                    slice_wf,
                );
                let _ = write!(
                    cap_buf,
                    "|stroke={rim_w:.1}/round/round,{rim}:{rim_rect}"
                );
                cap_layers += 3;
            }

            // Centered mark inside canonical 30×24 space stays within ±0.38*w of local_cx.
            if local_cx + w * 0.42 > 0.0 && local_cx - w * 0.42 < slice_wf {
                cap_layers += append_rex_mark_layers(
                    &mut cap_buf,
                    &mut has_cap_layer,
                    spec.mark,
                    scale,
                    x0,
                    y0,
                    (dim > 0.0).then_some((DEPTH_DARK_RGB, dim)),
                );
            }

            if cap_layers == 0 {
                continue;
            }

            // Punch true alpha=0 cutout from behind-capsules (using the immediately-in-front
            // capsule's halo) or from the front capsule (using the unseen corner dot notch).
            let cutout = if i > 0 {
                let front_scale = if count > 1 { DEPTH_SCALES[i - 1] } else { 1.0 };
                let fh = layout.base_h * front_scale;
                let fw = layout.base_w * front_scale;
                let fsc = fh / 24.0;
                let fx0 = (layout.cxs[i - 1] - slice_x0) - fw * 0.5;
                let fy0 = cy - fh * 0.5;
                let halo = fh * HALO_PAD_FRAC;
                let hx = fx0 + 1.2 * fsc - halo;
                let hy = fy0 + 1.2 * fsc - halo;
                let hw = 27.6 * fsc + halo * 2.0;
                let hh = 21.6 * fsc + halo * 2.0;
                (hx + hw > 0.0 && hx < slice_wf).then(|| {
                    clamped_rrect(hx, hy, hw, hh, fh * HALO_RADIUS_FRAC, slice_wf)
                })
            } else if key.unseen {
                let dot_x = x0 + REX_DOT_CX * scale;
                let dot_y = y0 + REX_DOT_CY * scale;
                let cut_r = REX_DOT_CUT_R * scale;
                (dot_x + cut_r > 0.0 && dot_x - cut_r < slice_wf)
                    .then(|| svg_circle(dot_x, dot_y, cut_r))
            } else {
                None
            };

            if has_layer {
                out.push('|');
            }
            has_layer = true;
            if let Some(cut_path) = cutout {
                let _ = write!(
                    out,
                    "clip={cap_layers},evenodd:M0 0 H{slice_w} V{VG_STACK_VB_H} H0 Z {cut_path}|{cap_buf}"
                );
            } else {
                out.push_str(&cap_buf);
            }
        }
        if key.unseen {
            let h = layout.base_h;
            let w = layout.base_w;
            let scale = h / 24.0;
            let x0 = (layout.cxs[0] - slice_x0) - w * 0.5;
            let y0 = cy - h * 0.5;
            let dot_x = x0 + REX_DOT_CX * scale;
            let dot_r = REX_DOT_R * scale;
            if dot_x + dot_r > 0.0 && dot_x - dot_r < slice_wf {
                append_rex_unseen_dot_fill_layers(out, &mut has_layer, scale, x0, y0);
            }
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
    fn generates_valid_rex_capsule_apc_for_every_embedded_program_icon() {
        let mut cache = IconStackCache::new(0.50);
        let term_cp = icon_str_cp(ICON_PROG_TERM);
        let mut cps = vec![term_cp];
        cps.extend(0x100073u32..=0x10009Bu32);
        cps.extend(0x1000E8u32..=0x1000EDu32);
        cps.push(0x1000F0u32);

        // 1-pane solo capsules (2 cells each) for every icon.
        for &cp in &cps {
            let key = StackKey::from_cps(&[cp], false).unwrap();
            assert_eq!(key.cells(), 2);
            let glyphs = cache.resolve(key);
            let slice = glyphs.as_slice();
            assert_eq!(slice.len(), 2);
            assert_eq!(slice[1] as u32, slice[0] as u32 + 1);
            for &c in slice {
                assert!(matches!(c as u32, 0x100100..=0x10017F));
                assert_eq!(T::char_width(c), 1);
                assert!(!T::is_vg_wide_icon(c));
            }
        }

        // 2-pane (4-cell) and 3-pane (5-cell) stacks covering every icon in front, mid, and back.
        for pair in cps.chunks(2) {
            let mut two = pair.to_vec();
            while two.len() < 2 {
                two.push(term_cp);
            }
            let key = StackKey::from_cps(&two, false).unwrap();
            assert_eq!(key.cells(), 4);
            let glyphs = cache.resolve(key);
            assert_eq!(glyphs.as_slice().len(), 4);
            for &c in glyphs.as_slice() {
                assert!(matches!(c as u32, 0x100180..=0x10027F));
            }
        }
        for chunk in cps.chunks(3) {
            let mut triple = chunk.to_vec();
            while triple.len() < 3 {
                triple.push(term_cp);
            }
            let key = StackKey::from_cps(&triple, false).unwrap();
            assert_eq!(key.cells(), 5);
            let glyphs = cache.resolve(key);
            assert_eq!(glyphs.as_slice().len(), 5);
            for &c in glyphs.as_slice() {
                assert!(matches!(c as u32, 0x100280..=0x1003FB));
            }
        }

        let apc = cache.take_pending_apc();
        assert!(!apc.is_empty());
        let msgs: Vec<&str> = apc.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        let expected_msgs = cps.len() * 2 + cps.len().div_ceil(2) * 4 + cps.len().div_ceil(3) * 5;
        assert_eq!(msgs.len(), expected_msgs);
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
                payload.len() < 32 * 1024,
                "slice payload exceeded Kitty 32KiB limit: {} bytes",
                payload.len()
            );
            assert!(
                payload.bytes().all(|b| (0x20..=0x7E).contains(&b) && b != b';'),
                "invalid bytes in composite vg payload"
            );
            for layer in payload.split('|') {
                let (hdr, path) = layer.split_once(':').unwrap();
                assert!(
                    hdr.starts_with("fill=")
                        || hdr.starts_with("stroke=")
                        || hdr.starts_with("clip="),
                    "unexpected layer hdr: {hdr}"
                );
                assert!(path.starts_with('M') || path.starts_with('m'));
                assert!(!hdr.contains(",fg"), "composite stack must not depend on fg: {hdr}");
            }
        }
    }

    #[test]
    fn bash_capsule_uses_neutral_rex_rim_without_green_border() {
        let mut cache = IconStackCache::new(0.50);
        let bash_key = StackKey::from_cps(&[0x10007B], false).unwrap();
        let _ = cache.resolve(bash_key);
        let apc = cache.take_pending_apc();
        assert!(apc.contains("#39a84f"));
        assert!(apc.contains("#1c7430"));
        assert!(apc.contains("#ffffff24"));
        assert!(apc.contains("#bbf7d0"));
        assert!(!apc.contains("#4ade8070"));
        assert!(!apc.contains("#4ade80bf"));
    }

    #[test]
    fn unseen_dot_renders_rex_blue_corner_badge_across_1p_2p_3p_stacks() {
        let mut cache = IconStackCache::new(0.50);
        let k1_plain = StackKey::from_cps(&[0x100074], false).unwrap();
        let k1_dot = StackKey::from_cps(&[0x100074], true).unwrap();
        let k2_dot = StackKey::from_cps(&[0x100075, 0x100095], true).unwrap();
        let k3_dot = StackKey::from_cps(&[0x100074, 0x100078, 0x10007A], true).unwrap();

        let g1_plain = cache.resolve(k1_plain);
        let apc_plain = cache.take_pending_apc();
        assert!(!apc_plain.contains("#74c0ff"));

        let g1_dot = cache.resolve(k1_dot);
        let g2_dot = cache.resolve(k2_dot);
        let g3_dot = cache.resolve(k3_dot);
        assert_ne!(g1_plain, g1_dot);
        assert_eq!(g2_dot.as_slice().len(), 4);
        assert_eq!(g3_dot.as_slice().len(), 5);

        let apc_dot = cache.take_pending_apc();
        assert!(apc_dot.contains("evenodd:"));
        assert!(!apc_dot.contains(",fg"));
        assert!(apc_dot.contains("#74c0ff"));
        assert!(apc_dot.contains("#2578e6"));
        assert!(apc_dot.contains("#ffffff80"));
        // 2p front capsule corner dot straddles slices 1 & 2, so both slices receive the dot layers.
        let msgs: Vec<&str> = apc_dot.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        assert_eq!(msgs.len(), 2 + 4 + 5);
        assert!(msgs[1].contains("#74c0ff"), "1p slice 1 must carry dot");
        assert!(msgs[3].contains("#74c0ff") && msgs[4].contains("#74c0ff"), "2p dot must stitch across slices 1 & 2");
    }

    #[test]
    fn lru_cache_partitions_buckets_and_resets_on_aspect_change() {
        let mut cache = IconStackCache::new(0.50);
        let k1 = StackKey::from_cps(&[0x100074], false).unwrap();
        let k2 = StackKey::from_cps(&[0x100074, 0x100078], false).unwrap();
        let k3 = StackKey::from_cps(&[0x100074, 0x100078, 0x10007A], false).unwrap();

        cache.begin_frame();
        let g1 = cache.resolve(k1);
        let g2 = cache.resolve(k2);
        let g3 = cache.resolve(k3);
        assert_eq!(g1.as_slice()[0] as u32, VG_STACK_1P_BASE);
        assert_eq!(g2.as_slice()[0] as u32, VG_STACK_2P_BASE);
        assert_eq!(g3.as_slice()[0] as u32, VG_STACK_3P_BASE);
        assert_eq!(g3.as_slice().len(), 5);
        let apc = cache.take_pending_apc();
        assert!(apc.contains("evenodd:"));

        // Cache hit emits zero APC bytes.
        assert_eq!(cache.resolve(k2), g2);
        assert!(cache.take_pending_apc().is_empty());

        // Aspect change invalidates all buckets and updates slice_w while preserving desired_cells=1.
        assert!(!cache.set_cell_aspect(0.50));
        assert!(cache.set_cell_aspect(0.42));
        assert!(cache.get(k1).is_none());
        assert!(cache.get(k2).is_none());
        assert!(cache.get(k3).is_none());
        let g2_new = cache.resolve(k2);
        let apc_new = cache.take_pending_apc();
        assert_eq!(g2_new.as_slice()[0] as u32, VG_STACK_2P_BASE);
        let expected_w = slice_width_for_aspect(0.42);
        assert!(f64::from(expected_w) / f64::from(VG_STACK_VB_H) < 0.42);
        assert!(apc_new.contains(&format!("vb=0,0,{expected_w},{VG_STACK_VB_H};fit=stretch;")));
    }
}
