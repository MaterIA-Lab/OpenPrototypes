//! Minimal static ELF64 writer: one read-execute segment, one zero-filled read-write segment.
pub const BASE: u64 = 0x400000;
pub const HDR: u64 = 64 + 56 * 3;
pub fn image(code: &[u8]) -> Vec<u8> {
    let mut o = vec![0x7F, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let w = |o: &mut Vec<u8>, v: u64, n: usize| o.extend(&v.to_le_bytes()[..n]);
    for (v, n) in [(2, 2), (62, 2), (1, 4), (BASE + HDR, 8), (64, 8), (0, 8), (0, 4), (64, 2), (56, 2), (3, 2), (0, 2), (0, 2), (0, 2)] { w(&mut o, v, n); }
    let len = HDR + code.len() as u64;
    for ph in [
        [1, 5, 0, BASE, BASE, len, len, 4096],
        [1, 6, 0, crate::x64::BSS as u64, crate::x64::BSS as u64, 0, crate::x64::BSS_SIZE, 4096],
        [0x6474e551, 6, 0, 0, 0, 0, 0, 16], // PT_GNU_STACK: no executable stack
    ] { w(&mut o, ph[0], 4); w(&mut o, ph[1], 4); for v in &ph[2..] { w(&mut o, *v, 8); } }
    o.extend(code);
    o
}
