use crate::icons::{ICON_TERM, vg_capsule_icon_layers};
use crate::vg_atlas::svg_rrect;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Dynamic Top Bar glass-capsule icon pool inside the reserved Glyph Protocol block
/// (`U+100100..=U+1003FF`, 768 codepoints partitioned into 3 per-width LRU buckets):
/// - 1-pane solo capsules (`2` cells): `U+100100..=U+10017F` (64 slots × 2 cells)
/// - 2-pane capsule stacks (`4` cells): `U+100180..=U+10027F` (64 slots × 4 cells)
/// - 3-pane capsule stacks (`6` cells): `U+100280..=U+1003FF` (64 slots × 6 cells)
pub(super) const VG_STACK_1P_BASE: u32 = 0x100100;
pub(super) const VG_STACK_2P_BASE: u32 = 0x100180;
pub(super) const VG_STACK_3P_BASE: u32 = 0x100280;
pub(super) const VG_STACK_BUCKET_SLOTS: usize = 64;
pub(super) const MAX_STACK_ICONS: usize = 3;
pub(super) const MAX_STACK_CELLS: usize = 6;
const VG_STACK_VB_H: u32 = 1450;

// Light 16% + Wide Glass Capsule (Centered) visual parameters.
const CAPSULE_H_FRAC: f64 = 0.92;
const SOLO_CAPSULE_AR: f64 = 1.12;
const STACK_CAPSULE_AR: f64 = 1.22;
const STACK_STEP_FRAC: f64 = 0.84; // 16% overlap
const SPAN_FILL_FRAC: f64 = 0.96;
const CAPSULE_RADIUS_FRAC: f64 = 0.30;
const HALO_PAD_FRAC: f64 = 0.08;
const HALO_RADIUS_EXTRA: f64 = 0.45;
const FRONT_INNER_FRAC: f64 = 0.78;
const BACK_INNER_FRAC: f64 = 0.72;
const FRONT_FILL_HEX: &str = "#151624";
const BACK_FILL_HEX: &str = "#12131f";
const FRONT_SHEEN_TOP: &str = "#cdd6f42e"; // 18%
const BACK_SHEEN_TOP: &str = "#cdd6f417"; // 9%
const SHEEN_MID: &str = "#cdd6f405"; // 2%
const FRONT_RIM_HEX: &str = "#cdd6f452"; // 32%
const BACK_RIM_HEX: &str = "#cdd6f429"; // 16%
const RIM_STROKE_W: f64 = 64.0;
/// Gentle 8% blend toward `#12131f` for back capsule artwork (matching 0.92 opacity on dark glass).
const BACK_ICON_DIM: f64 = 0.08;
const BACK_CAPSULE_RGB: (u8, u8, u8) = (0x12, 0x13, 0x1f);
/// Pin monochrome `ICON_TERM` to crisp neutral slate inside dark glass capsules
/// so cell `fg` remains free for live `body_bg` cutout halos.
const FALLBACK_TERM_HEX: &str = "#9399b2";
/// Horizontal clamp margin for off-screen capsule rect edges inside each 1-cell slice:
/// `vb_size = 1450`, so `[-1000, slice_w + 1000]` stays strictly inside Kitty's
/// `[-1450, slice_w + 1450]` coordinate limit while keeping off-screen corners invisible.
const SLICE_CLAMP_PAD: f64 = 1000.0;

/// Ordered 1-, 2-, or 3-icon glass capsule key (`icons[0]` is front/active pane; `icons[1..len]` cascade right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct StackKey {
    icons: [u32; MAX_STACK_ICONS],
    len: u8,
}

impl StackKey {
    pub fn from_cps(cps: &[u32]) -> Option<Self> {
        let len = cps.len().min(MAX_STACK_ICONS);
        if len == 0 {
            return None;
        }
        let fallback = icon_str_cp(ICON_TERM);
        let mut icons = [0u32; MAX_STACK_ICONS];
        for (slot, &cp) in icons.iter_mut().zip(cps.iter()).take(len) {
            *slot = if vg_capsule_icon_layers(cp).is_some() {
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

    pub fn cells(&self) -> usize {
        usize::from(self.len) * 2
    }
}

/// Resolved 2-, 4-, or 6-cell composite glyph sequence for a Top Bar glass capsule icon cluster.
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

#[derive(Debug)]
struct StackBucket {
    base_cp: u32,
    cells: usize,
    by_key: HashMap<StackKey, usize>,
    slots: Vec<Option<SlotEntry>>,
}

impl StackBucket {
    fn new(base_cp: u32, cells: usize) -> Self {
        Self {
            base_cp,
            cells,
            by_key: HashMap::new(),
            slots: (0..VG_STACK_BUCKET_SLOTS).map(|_| None).collect(),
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

/// On-demand per-width LRU cache mapping 1-, 2-, or 3-pane icon stacks to 2-, 4-, or 6-cell
/// `fmt=vg` glass capsule glyph sequences.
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
                StackBucket::new(VG_STACK_1P_BASE, 2),
                StackBucket::new(VG_STACK_2P_BASE, 4),
                StackBucket::new(VG_STACK_3P_BASE, 6),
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

    /// Resolve (and register if unseen) a 2-, 4-, or 6-cell glass capsule sequence for `key`.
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

fn blend_hex_toward_capsule(hex: &str, t: f64) -> Option<String> {
    let bytes = hex.as_bytes();
    if bytes.len() != 6 && bytes.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let inv = 1.0 - t;
    let nr = (f64::from(r) * inv + f64::from(BACK_CAPSULE_RGB.0) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let ng = (f64::from(g) * inv + f64::from(BACK_CAPSULE_RGB.1) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let nb = (f64::from(b) * inv + f64::from(BACK_CAPSULE_RGB.2) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    if bytes.len() == 8 {
        Some(format!("#{nr:02x}{ng:02x}{nb:02x}{}", &hex[6..8]))
    } else {
        Some(format!("#{nr:02x}{ng:02x}{nb:02x}"))
    }
}

fn rewrite_paint_prefix(out: &mut String, prefix: &str, dim: bool) {
    // Monochrome ICON_TERM uses `fg`; pin it so cell `fg` remains free for live `body_bg` cutouts.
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
                && let Some(blended) =
                    blend_hex_toward_capsule(&src[i + 1..i + 1 + take], BACK_ICON_DIM)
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
    let Some(spec) =
        vg_capsule_icon_layers(cp).or_else(|| vg_capsule_icon_layers(icon_str_cp(ICON_TERM)))
    else {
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

struct CapsuleLayout {
    cap_w: f64,
    cap_h: f64,
    cxs: [f64; MAX_STACK_ICONS],
}

fn capsule_layout(count: usize, total_w: f64) -> CapsuleLayout {
    let target_h = f64::from(VG_STACK_VB_H) * CAPSULE_H_FRAC;
    let mut cxs = [0.0; MAX_STACK_ICONS];
    if count <= 1 {
        let max_w = total_w * SPAN_FILL_FRAC;
        let cap_h = target_h.min(max_w / SOLO_CAPSULE_AR);
        let cap_w = max_w.min(cap_h * SOLO_CAPSULE_AR);
        cxs[0] = total_w * 0.5;
        CapsuleLayout { cap_w, cap_h, cxs }
    } else {
        let n = count.min(MAX_STACK_ICONS);
        let max_w = (total_w * SPAN_FILL_FRAC) / (1.0 + (n - 1) as f64 * STACK_STEP_FRAC);
        let cap_h = target_h.min(max_w / STACK_CAPSULE_AR);
        let cap_w = cap_h * STACK_CAPSULE_AR;
        let step = cap_w * STACK_STEP_FRAC;
        let span = cap_w + (n - 1) as f64 * step;
        let start_cx = (total_w - span) * 0.5 + cap_w * 0.5;
        for (i, cx) in cxs.iter_mut().enumerate().take(n) {
            *cx = start_cx + i as f64 * step;
        }
        CapsuleLayout { cap_w, cap_h, cxs }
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
    let layout = capsule_layout(count, total_w);
    let rad = layout.cap_h * CAPSULE_RADIUS_FRAC;

    for slice_idx in 0..cells as u32 {
        let cp = base_cp + slice_idx;
        let slice_x0 = f64::from(slice_idx) * slice_wf;
        let _ = write!(
            out,
            "\x1b_25a1;r;cp={cp:x};fmt=vg;reply=0;vb=0,0,{slice_w},{VG_STACK_VB_H};fit=stretch;"
        );
        let mut has_layer = false;
        // Paint back-to-front so index 0 (active pane) always sits on top on the left.
        for i in (0..count).rev() {
            let local_cx = layout.cxs[i] - slice_x0;
            let bx = local_cx - layout.cap_w * 0.5;
            let by = cy - layout.cap_h * 0.5;
            let front = i == 0;
            let has_behind = i + 1 < count;
            let halo = if has_behind {
                layout.cap_h * HALO_PAD_FRAC
            } else {
                0.0
            };
            if bx + layout.cap_w + halo <= 0.0 || bx - halo >= slice_wf {
                continue;
            }

            if has_behind {
                if has_layer {
                    out.push('|');
                }
                has_layer = true;
                let halo_rect = clamped_rrect(
                    bx - halo,
                    by - halo,
                    layout.cap_w + halo * 2.0,
                    layout.cap_h + halo * 2.0,
                    rad + halo * HALO_RADIUS_EXTRA,
                    slice_wf,
                );
                let _ = write!(out, "fill=nonzero,fg:{halo_rect}");
            }

            if bx + layout.cap_w > 0.0 && bx < slice_wf {
                let cap_rect = clamped_rrect(bx, by, layout.cap_w, layout.cap_h, rad, slice_wf);
                let fill_hex = if front { FRONT_FILL_HEX } else { BACK_FILL_HEX };
                let sheen_top = if front {
                    FRONT_SHEEN_TOP
                } else {
                    BACK_SHEEN_TOP
                };
                let rim_hex = if front { FRONT_RIM_HEX } else { BACK_RIM_HEX };
                let y1 = by + layout.cap_h;
                if has_layer {
                    out.push('|');
                }
                has_layer = true;
                let _ = write!(
                    out,
                    "fill=nonzero,{fill_hex}:{cap_rect}|fill=nonzero,lin(0 {by:.1} 0 {y1:.1} / 0 {sheen_top} / 0.48 {SHEEN_MID} / 1 #00000000):{cap_rect}"
                );
                let inset = RIM_STROKE_W * 0.5;
                let rim_rect = clamped_rrect(
                    bx + inset,
                    by + inset,
                    layout.cap_w - RIM_STROKE_W,
                    layout.cap_h - RIM_STROKE_W,
                    (rad - inset).max(0.0),
                    slice_wf,
                );
                let _ = write!(out, "|stroke={RIM_STROKE_W:.0},{rim_hex}:{rim_rect}");
            }

            let inner = layout.cap_h * if front { FRONT_INNER_FRAC } else { BACK_INNER_FRAC };
            if local_cx + inner * 0.58 > 0.0 && local_cx - inner * 0.58 < slice_wf {
                append_transformed_icon_layers(
                    out,
                    &mut has_layer,
                    icons[i],
                    local_cx,
                    cy,
                    inner,
                    !front,
                );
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
    fn generates_valid_glass_capsule_apc_for_every_embedded_program_icon() {
        let mut cache = IconStackCache::new(0.50);
        let term_cp = icon_str_cp(ICON_TERM);
        let mut cps = vec![term_cp];
        cps.extend(0x100073u32..=0x10009Bu32);

        // 1-pane solo capsules (2 cells each) for every icon.
        for &cp in &cps {
            let key = StackKey::from_cps(&[cp]).unwrap();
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

        // 2-pane (4-cell) and 3-pane (6-cell) stacks covering every icon in front and back.
        for pair in cps.chunks(2) {
            let mut two = pair.to_vec();
            while two.len() < 2 {
                two.push(term_cp);
            }
            let key = StackKey::from_cps(&two).unwrap();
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
            let key = StackKey::from_cps(&triple).unwrap();
            assert_eq!(key.cells(), 6);
            let glyphs = cache.resolve(key);
            assert_eq!(glyphs.as_slice().len(), 6);
            for &c in glyphs.as_slice() {
                assert!(matches!(c as u32, 0x100280..=0x1003FF));
            }
        }

        let apc = cache.take_pending_apc();
        assert!(!apc.is_empty());
        let msgs: Vec<&str> = apc.split("\x1b\\").filter(|s| !s.is_empty()).collect();
        let expected_msgs = cps.len() * 2 + cps.len().div_ceil(2) * 4 + cps.len().div_ceil(3) * 6;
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
                    hdr.starts_with("fill=") || hdr.starts_with("stroke="),
                    "unexpected layer hdr: {hdr}"
                );
                assert!(path.starts_with('M') || path.starts_with('m'));
                assert!(!hdr.contains(",fg,m "), "unpinned ICON_TERM fg in {hdr}");
            }
        }
    }

    #[test]
    fn bash_inside_glass_capsule_uses_unboxed_inner_artwork() {
        let mut cache = IconStackCache::new(0.50);
        let bash_key = StackKey::from_cps(&[0x10007B]).unwrap();
        let _ = cache.resolve(bash_key);
        let apc = cache.take_pending_apc();
        // Should contain the glass capsule dark fill (#151624) and crisp $_ (#f8fafc, #4ade80),
        // NOT the standalone Bash Obsidian badge gradient (#2b3344 -> #171b26).
        assert!(apc.contains("#151624"));
        assert!(apc.contains("#f8fafc"));
        assert!(apc.contains("#4ade80"));
        assert!(!apc.contains("#2b3344"));
    }

    #[test]
    fn lru_cache_partitions_buckets_and_resets_on_aspect_change() {
        let mut cache = IconStackCache::new(0.50);
        let k1 = StackKey::from_cps(&[0x100074]).unwrap();
        let k2 = StackKey::from_cps(&[0x100074, 0x100078]).unwrap();
        let k3 = StackKey::from_cps(&[0x100074, 0x100078, 0x10007A]).unwrap();

        cache.begin_frame();
        let g1 = cache.resolve(k1);
        let g2 = cache.resolve(k2);
        let g3 = cache.resolve(k3);
        assert_eq!(g1.as_slice()[0] as u32, VG_STACK_1P_BASE);
        assert_eq!(g2.as_slice()[0] as u32, VG_STACK_2P_BASE);
        assert_eq!(g3.as_slice()[0] as u32, VG_STACK_3P_BASE);
        let apc = cache.take_pending_apc();
        // Multi-pane stacks emit live `fg` halo cutouts between overlapping capsules.
        assert!(apc.contains("fill=nonzero,fg:"));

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
