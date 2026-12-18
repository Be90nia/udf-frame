//! 区域读侧扫描共享夹具（issue#247）：**确定性字节构造器**，bench / 集成测试 /
//! golden 生成器同源引一份（禁两份漂移的构造器）。只构造、不解析——零 infra
//! 内部件引用 ⇒ 任何目标可 `#[path = "../src/test_support/view_region_fixture.rs"]`
//! 引入（形态照 `compose_matrix_fixture.rs`）。

// 每个目标使用的子集不同（bench 只用扫描夹具、golden 生成器还用 bytes 夹具）。
#![allow(dead_code)]

use skeleton::view::region_layout::{
    ENTRY_LEN, ENTRY_OFFSET_BINDING_ID, ENTRY_OFFSET_KIND, ENTRY_OFFSET_LEN, ENTRY_OFFSET_OFFSET,
    HEADER_LEN, INDEX_OFFSET_V1, OFFSET_BINDING_COUNT, OFFSET_FLAGS, OFFSET_INDEX_OFFSET,
    OFFSET_MAGIC, OFFSET_PROTOCOL, OFFSET_PUBLISH_SEQ, OFFSET_REGION_ID, SEG_ALIGN, TAG_BYTES,
    TAG_U64, TLV_HEADER_LEN,
};
use skeleton::view::{BindingDecl, PayloadTag};

/// 条目 ID 分布（issue#247 测试矩阵：dense / sparse / hostile 三分布）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dist {
    /// `0..n` 顺序（密集域、缓存友好）。
    Dense,
    /// 乘奇数常数（mod 2³² 双射 ⇒ 恒唯一）的大步距（稀疏高域）。
    Sparse,
    /// 位反转序（u32 双射 ⇒ 恒唯一；索引序与 ID 序反向交错，最不利预取）。
    Hostile,
}

/// 分布到 ID 序列（三分布对任意 n 均无重复——重复检测正确性由专门测试钉）。
pub fn ids(n: usize, dist: Dist) -> Vec<u32> {
    (0..n as u32)
        .map(|i| match dist {
            Dist::Dense => i,
            Dist::Sparse => i.wrapping_mul(4_099).wrapping_add(1),
            Dist::Hostile => i.reverse_bits(),
        })
        .collect()
}

/// 扫描基准声名表：kind = 1（与夹具条目一致）。
pub const DECLS_KIND1: [BindingDecl; 1] = [BindingDecl {
    path: "/x",
    kind: PayloadTag(1),
}];

/// 原始装配（view_region_wire.rs 的 `region_raw` 同构；offset/len 由调用方给，
/// 含敌意值）：Header 32B + 索引 + arena。字节位全部经冻结偏移常量落位
/// （与 `skeleton::view::region_layout` 对表，禁裸序号）。
pub fn assemble_region(
    sequence: u64,
    region_id: u32,
    entries: &[(u32, u16, u64, u32)],
    arena: &[u8],
) -> Vec<u8> {
    let mut out = vec![0u8; HEADER_LEN + entries.len() * ENTRY_LEN];
    out[OFFSET_MAGIC..OFFSET_PROTOCOL].copy_from_slice(b"UVBR");
    out[OFFSET_PROTOCOL..OFFSET_FLAGS].copy_from_slice(&1u16.to_le_bytes());
    out[OFFSET_PUBLISH_SEQ..OFFSET_REGION_ID].copy_from_slice(&sequence.to_le_bytes());
    out[OFFSET_REGION_ID..OFFSET_BINDING_COUNT].copy_from_slice(&region_id.to_le_bytes());
    out[OFFSET_BINDING_COUNT..OFFSET_INDEX_OFFSET]
        .copy_from_slice(&(entries.len() as u32).to_le_bytes());
    out[OFFSET_INDEX_OFFSET..HEADER_LEN].copy_from_slice(&INDEX_OFFSET_V1.to_le_bytes());
    for (i, (id, kind, off, len)) in entries.iter().enumerate() {
        let e = &mut out[HEADER_LEN + i * ENTRY_LEN..][..ENTRY_LEN];
        e[ENTRY_OFFSET_BINDING_ID..ENTRY_OFFSET_KIND].copy_from_slice(&id.to_le_bytes());
        e[ENTRY_OFFSET_KIND..ENTRY_OFFSET_KIND + 2].copy_from_slice(&kind.to_le_bytes());
        e[ENTRY_OFFSET_OFFSET..ENTRY_OFFSET_LEN].copy_from_slice(&off.to_le_bytes());
        e[ENTRY_OFFSET_LEN..ENTRY_OFFSET_LEN + 4].copy_from_slice(&len.to_le_bytes());
        // kind 后 2B 填充与 gen（末 4B）恒 0：`vec![0u8; _]` 已置零。
    }
    out.extend_from_slice(arena);
    out
}

fn tlv_u64(id: u32) -> Vec<u8> {
    let mut t = Vec::with_capacity(TLV_HEADER_LEN + 8);
    t.push(TAG_U64);
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&u64::from(id).to_le_bytes());
    t
}

/// N 条目扫描夹具：每绑定一段 `u64` TLV（值 = binding_id，可对账），kind = 1。
/// 段 13B（5B 头 + 8B 载荷），8 对齐后占 16B；arena 紧随索引区。
pub fn region_scan_fixture(n: usize, dist: Dist) -> Vec<u8> {
    region_scan_fixture_kinds(n, dist, |_| 1)
}

/// N 条目扫描夹具（kind 参数化变体，G39-D4 reader 资源臂）：同
/// [`region_scan_fixture`]，段 kind 由 `kind_of(index)` 决定——声明词表规模 ×
/// 已知率的可复现构造面（bench 与测试同源引一份，禁两份漂移的构造器）。
pub fn region_scan_fixture_kinds(n: usize, dist: Dist, kind_of: impl Fn(usize) -> u16) -> Vec<u8> {
    const SEG_U64: usize = TLV_HEADER_LEN + 8; // 13B
    const PAD: usize = SEG_ALIGN - SEG_U64 % SEG_ALIGN; // 3B（补零到 16）
    let id_seq = ids(n, dist);
    let index_end = HEADER_LEN + n * ENTRY_LEN;
    let mut entries = Vec::with_capacity(n);
    let mut arena = Vec::with_capacity(n * (SEG_U64 + PAD));
    for (i, &id) in id_seq.iter().enumerate() {
        let off = index_end + arena.len();
        entries.push((id, kind_of(i), off as u64, SEG_U64 as u32));
        let seg = tlv_u64(id);
        arena.extend_from_slice(&seg);
        arena.extend_from_slice(&[0u8; PAD]);
    }
    assemble_region(2, 0, &entries, &arena)
}

/// 大字节载荷夹具：单条目 `TAG_BYTES`（kind = 1），载荷 `payload_len` 字节
/// 确定性填充（`i % 251`，禁随机——golden 与配对两侧必须逐字节同源）。
pub fn region_bytes_fixture(payload_len: usize) -> Vec<u8> {
    let index_end = HEADER_LEN + ENTRY_LEN;
    let seg_len = TLV_HEADER_LEN + payload_len;
    let padded = (seg_len + SEG_ALIGN - 1) & !(SEG_ALIGN - 1);
    let mut arena = Vec::with_capacity(padded);
    arena.push(TAG_BYTES);
    arena.extend_from_slice(&(payload_len as u32).to_le_bytes());
    arena.extend((0..payload_len).map(|i| (i % 251) as u8));
    arena.resize(padded, 0);
    assemble_region(2, 0, &[(0, 1, index_end as u64, seg_len as u32)], &arena)
}
