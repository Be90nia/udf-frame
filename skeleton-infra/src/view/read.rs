//! 读侧参考实现（规格 §5.3 + `docs/view-region-spec.md` v1）：把「未知标签跳过 +
//! 计数 + resync 提示」的语义**实现一次**，TS/Python/C 镜像读器按同一语义复刻。
//!
//! 两个**独立入口**（#171 addendum 第 4 条）+ 一个**值面旁路**（#247）：
//!
//! - [`RegionReader::read_snapshot`]：不可变字节快照（整读拷贝形态）。普通 load，
//!   单次扫描，序列必须为 even；结构损坏走 typed `Err(RegionError)`。
//! - [`RegionReader::read_lock_free`]：SAB 直读形态。对 backing 的 8 字节对齐
//!   序列做 **acquire load → 扫描 → acquire load**，前后必须相等且为 even；有界
//!   重试，耗尽 ⇒ 可见的 `RetryExhausted`（写者忙不能把读者拖成死循环）。
//! - [`RegionReader::read_snapshot_raw`]：快照形态的**二进制旁路**——同一扫描，
//!   值面改 [`RawValue`]（`TAG_BYTES`/`TAG_UTF8` 借用输入字节，零拷贝零逐字节
//!   `Value` 物化）。**只有快照形态可借用**：SAB 字节不能越过 `with_bytes` 调用
//!   存活，故 lock-free 入口恒走 owned 值面；[`RawValue::into_value`] 与默认值
//!   面逐字节等价（wire schema 不因旁路改变）。
//!
//! 版本闸（#187）：`protocol_version` 是 **bootstrap 布局 major**。不支持即返回
//! `UnsupportedVersion`，**不解释任何 v1 偏移/计数/条目**；条目级未知 `kind`/未知
//! TLV `tag` 的跳过只在 major 已支持后适用。
//!
//! # seqlock 内存序论证（对照写侧发布算法，规格 §3）
//!
//! 写事务 = `release store(odd) → 写段字节 → 写索引+Header（跳过序列字节）→
//! release store(even)`。even 的 release store 是**唯一提交点**：程序序保证同一线程
//! 内全部段/索引字节写在它**之前**完成，acquire 读到该 even 的读者与之构成
//! synchronize-with，因此提交后全部字节对读者可见（拷贝形 backing 的字节写在
//! 同一临界区内，序列镜像 release store 同点生效——`VecBacking`）。odd 窗口内的
//! 任何读要么被快照入口拒收（odd），要么被 lock-free 入口的前后相等判据丢弃重试
//! ——**撕裂快照永不可接受**；序列禁 wrapping（代次耗尽 = 写侧 typed
//! `RegionFailure::GenerationExhausted`，不复用旧代次），读者对任意 even 值（含
//! u64 邻近上界）照常解释。
//!
//! 「未知标签的判定权在读侧」（谁更懂自己的 schema 谁判）：区域段的值类型 tag 是
//! 协议自描述层（本读器按 tag 空间判已知）；载荷形状 kind 是 schema 层，判定集
//! 由调用方传入（[`decode_batch`] / [`RegionReader`] 的 `decls` 声明词表）。
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::Value;
use skeleton::view::region_layout::{
    ENTRY_LEN, ENTRY_OFFSET_BINDING_ID, ENTRY_OFFSET_KIND, ENTRY_OFFSET_LEN, ENTRY_OFFSET_OFFSET,
    HEADER_LEN, INDEX_OFFSET_V1, MAGIC, OFFSET_BINDING_COUNT, OFFSET_FLAGS, OFFSET_INDEX_OFFSET,
    OFFSET_MAGIC, OFFSET_PROTOCOL, OFFSET_PUBLISH_SEQ, OFFSET_REGION_ID, SEG_ALIGN, TAG_BYTES,
    TAG_F64, TAG_I64, TAG_JSON, TAG_NULL, TAG_U64, TAG_UTF8, TLV_HEADER_LEN,
};
use skeleton::view::{BindingDecl, PROTOCOL_VERSION};

use super::{BindingId, Patch, RegionBacking, RegionError, SeqError};

/// 一区解析结果（缺失者缺席；跳过经计数与提示显形，不静默）。
#[derive(Debug)]
pub struct RegionRead {
    /// 已解出的绑定值（未知 tag/kind/畸形段整条缺席）。
    pub values: Vec<(BindingId, Value)>,
    /// 跳过计数（累计只增，降级显形）。
    pub unknown_tags_skipped: u64,
    /// 任一未知标签/畸形段 ⇒ 宿主应做全量重取。
    pub needs_resync: bool,
    /// 区域代次（变化即 UI 重映射握手）。
    pub region_id: u32,
    /// 本次读取观察到的**稳定 even** 发布序列：与 `PatchBatch::to_version` /
    /// `Snapshot::version` 同源同值（桥唯一 watermark）。
    pub sequence: u64,
}
/// 区域读侧结果的通用核（值面参数化：`Value` = 默认 JSON 值面，
/// [`RawValue`] = 零拷贝旁路值面；两入口共享同一扫描，禁第二套解析器）。
struct ScanOut<V> {
    values: Vec<(BindingId, V)>,
    unknown_tags_skipped: u64,
    needs_resync: bool,
    region_id: u32,
    sequence: u64,
}

/// TLV 载荷值面 sink：逐 tag 解码由值面自决（未知 tag/定宽不符等仍报
/// [`SegFault`]）。两实现共享同一段解析循环。
trait TlvSink<'a>: Sized {
    fn from_tlv(tag: u8, payload: &'a [u8]) -> Result<Self, SegFault>;
    /// 多 TLV 段的组合值面（`Value` = Array；`RawValue` = List）。
    fn combine(values: Vec<Self>) -> Self;
}

/// 零拷贝旁路值面（#247）：`TAG_BYTES`/`TAG_UTF8` 借用输入字节，不物化逐字节
/// `Value::Array`。[`RawValue::into_value`] 与默认值面逐字节等价（wire schema
/// 不因旁路改变）。仅快照入口提供——SAB 字节不能越过 `with_bytes` 调用存活。
#[derive(Debug, Clone, PartialEq)]
pub enum RawValue<'a> {
    U64(u64),
    I64(i64),
    F64(f64),
    Utf8(&'a str),
    /// 借用输入区域的原始字节段（零拷贝）。
    Bytes(&'a [u8]),
    Json(Value),
    Null,
    /// 多 TLV 段的组合值面（与默认值面的 `Value::Array` 语义对齐；v1 写侧约定
    /// 一绑定恰一 TLV，此变体只由非约定段产生）。
    List(Vec<RawValue<'a>>),
}

impl TlvSink<'_> for Value {
    fn from_tlv(tag: u8, payload: &[u8]) -> Result<Self, SegFault> {
        Ok(match tag {
            TAG_U64 => Value::from(u64::from_le_bytes(fixed8(payload)?)),
            TAG_I64 => Value::from(i64::from_le_bytes(fixed8(payload)?)),
            TAG_F64 => {
                let f = f64::from_le_bytes(fixed8(payload)?);
                // #153：非有限值在 JSON 值模型里无法表示，禁静默映射成 null。
                if !f.is_finite() {
                    return Err(SegFault::BadPayload);
                }
                Value::from(f)
            }
            TAG_UTF8 => {
                Value::from(std::str::from_utf8(payload).map_err(|_| SegFault::BadPayload)?)
            }
            // 默认值面：wire schema 钉死为逐字节数字数组（#247 保持不变；大载荷
            // 走 `read_snapshot_raw` 旁路，见 [`RawValue`]）。
            TAG_BYTES => Value::Array(payload.iter().map(|b| Value::from(*b)).collect()),
            TAG_JSON => {
                serde_json::from_slice::<Value>(payload).map_err(|_| SegFault::BadPayload)?
            }
            TAG_NULL => {
                if !payload.is_empty() {
                    return Err(SegFault::BadTagLength);
                }
                Value::Null
            }
            _ => return Err(SegFault::UnknownTag), // 整段失效（§C）
        })
    }
    fn combine(values: Vec<Self>) -> Self {
        Value::Array(values)
    }
}

impl<'a> TlvSink<'a> for RawValue<'a> {
    fn from_tlv(tag: u8, payload: &'a [u8]) -> Result<Self, SegFault> {
        Ok(match tag {
            TAG_U64 => RawValue::U64(u64::from_le_bytes(fixed8(payload)?)),
            TAG_I64 => RawValue::I64(i64::from_le_bytes(fixed8(payload)?)),
            TAG_F64 => {
                let f = f64::from_le_bytes(fixed8(payload)?);
                if !f.is_finite() {
                    return Err(SegFault::BadPayload);
                }
                RawValue::F64(f)
            }
            TAG_UTF8 => {
                RawValue::Utf8(std::str::from_utf8(payload).map_err(|_| SegFault::BadPayload)?)
            }
            // 旁路值面：原始字节原样借用，零拷贝零放大。
            TAG_BYTES => RawValue::Bytes(payload),
            TAG_JSON => RawValue::Json(
                serde_json::from_slice::<Value>(payload).map_err(|_| SegFault::BadPayload)?,
            ),
            TAG_NULL => {
                if !payload.is_empty() {
                    return Err(SegFault::BadTagLength);
                }
                RawValue::Null
            }
            _ => return Err(SegFault::UnknownTag),
        })
    }
    fn combine(values: Vec<Self>) -> Self {
        RawValue::List(values)
    }
}

impl<'a> RawValue<'a> {
    /// 与默认值面逐字节等价的转换（`Bytes` = 逐字节 `Value::Array`，schema 平价；
    /// 差分测试以此咬「旁路值面 ≡ 默认值面」）。
    pub fn into_value(self) -> Value {
        match self {
            RawValue::U64(v) => Value::from(v),
            RawValue::I64(v) => Value::from(v),
            RawValue::F64(v) => Value::from(v),
            RawValue::Utf8(s) => Value::from(s),
            RawValue::Bytes(b) => Value::Array(b.iter().map(|x| Value::from(*x)).collect()),
            RawValue::Json(v) => v,
            RawValue::Null => Value::Null,
            RawValue::List(vs) => Value::Array(vs.into_iter().map(RawValue::into_value).collect()),
        }
    }
}

/// [`RegionReader::read_snapshot_raw`] 的一区解析结果（计数器与 [`RegionRead`]
/// 同语义；`values` 的 `Bytes`/`Utf8` 变体借用输入字节）。
#[derive(Debug)]
pub struct RegionReadRaw<'a> {
    /// 已解出的绑定值（未知 tag/kind/畸形段整条缺席）。
    pub values: Vec<(BindingId, RawValue<'a>)>,
    /// 跳过计数（累计只增，降级显形）。
    pub unknown_tags_skipped: u64,
    /// 任一未知标签/畸形段 ⇒ 宿主应做全量重取。
    pub needs_resync: bool,
    /// 区域代次（变化即 UI 重映射握手）。
    pub region_id: u32,
    /// 本次读取观察到的**稳定 even** 发布序列。
    pub sequence: u64,
}

impl RegionRead {
    fn from_scan(s: ScanOut<Value>) -> Self {
        RegionRead {
            values: s.values,
            unknown_tags_skipped: s.unknown_tags_skipped,
            needs_resync: s.needs_resync,
            region_id: s.region_id,
            sequence: s.sequence,
        }
    }
}

impl<'a> RegionReadRaw<'a> {
    fn from_scan(s: ScanOut<RawValue<'a>>) -> Self {
        RegionReadRaw {
            values: s.values,
            unknown_tags_skipped: s.unknown_tags_skipped,
            needs_resync: s.needs_resync,
            region_id: s.region_id,
            sequence: s.sequence,
        }
    }
}

/// 逐条目解码故障：**整段失效**（多 TLV 值里坏一条不得把半解数组当完整值，
/// §C），计数一次 + 置 resync；其余独立条目照常保留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SegFault {
    Truncated,
    BadTagLength,
    BadPayload,
    UnknownTag,
}

/// 区域读侧参考实现。
pub struct RegionReader;

impl RegionReader {
    /// `read_lock_free` 的缺省重试次数（足够跨过任何一次写事务的长度）。
    pub const DEFAULT_RETRIES: u32 = 8;

    /// 不可变字节快照入口：普通 load，单次扫描，序列须为 even（odd = 写事务
    /// 进行中 ⇒ `WriterInProgress`，宿主重取快照或改用 lock-free 入口）。
    ///
    /// 未知 tag/`.kind` ⇒ 跳过该项 + 计数 + `needs_resync`；**禁整区失败**。
    /// 结构损坏（magic/版本/偏移/几何/截断）= 索引不可信 ⇒ `Err(RegionError)`。
    pub fn read_snapshot(bytes: &[u8], decls: &[BindingDecl]) -> Result<RegionRead, RegionError> {
        scan::<Value>(bytes, decls, None).map(RegionRead::from_scan)
    }
    /// 快照形态的**二进制旁路**（#247）：与 [`Self::read_snapshot`] 同一扫描，
    /// 值面换成 [`RawValue`]——`TAG_BYTES`/`TAG_UTF8` 借用输入字节，大载荷零
    /// 逐字节 `Value` 物化（默认入口的 wire schema 保持逐字节数字数组不变，
    /// golden 夹具逐字节钉住）。语义（版本闸/跳过计数/resync/重复 BindingId
    /// 判定）与默认入口完全一致；[`RawValue::into_value`] 与默认入口逐字节
    /// 等价（差分测试咬）。
    ///
    /// **仅快照形态提供**：lock-free 入口的字节在 `with_bytes` 回调结束后即
    /// 失效，借用值面无法越过该边界——那部分载荷仍走 owned 值面。
    pub fn read_snapshot_raw<'a>(
        bytes: &'a [u8],
        decls: &[BindingDecl],
    ) -> Result<RegionReadRaw<'a>, RegionError> {
        scan::<RawValue>(bytes, decls, None).map(RegionReadRaw::from_scan)
    }

    /// SAB 直读入口：`acquire load → 扫描 → acquire load`，两次相等且为 even 才
    /// 接受（写者 odd 期间或前后变化一律重试）；重试耗尽 ⇒ 可见的 writer-busy。
    ///
    /// **一致性判定权只在原子序列**：`with_bytes` 借出的就是共享内存，header
    /// `8..16` 的 8 字节普通读可能撕裂（低半旧/高半新）——扫描期因此**不解释**
    /// 字节里的序列（见私有 `scan` 的 `authoritative_seq` 参数）。耗尽时若最后一次原子观测
    /// 仍为 odd ⇒ `WriterInProgress`；序列一直在 even 之间变化 ⇒ `RetryExhausted`。
    ///
    /// 与 [`Self::read_snapshot`] 是**两个独立入口**：后者读不可变字节副本（无并发
    /// 写者，字节即真相），本入口要求 backing 提供对齐原子序列能力。
    pub fn read_lock_free(
        backing: &dyn RegionBacking,
        decls: &[BindingDecl],
        retries: u32,
    ) -> Result<RegionRead, RegionError> {
        let attempts = retries.max(1);
        let mut last_seen = None;
        for _ in 0..attempts {
            let before = load_seq(backing)?;
            last_seen = Some(before);
            if before % 2 != 0 {
                continue; // odd = 写事务进行中：本次不得接受
            }
            let mut slot: Option<Result<RegionRead, RegionError>> = None;
            let scanned = catch_unwind(AssertUnwindSafe(|| {
                backing.with_bytes(&mut |bytes| {
                    // 判定权只在原子序列：扫描期不读字节 8..16（共享内存上的普通
                    // 8 字节读可撕裂，读出的 odd 是伪影而非写者状态）。
                    slot =
                        Some(scan::<Value>(bytes, decls, Some(before)).map(RegionRead::from_scan));
                })
            }));
            if scanned.is_err() {
                return Err(RegionError::BackingPanicked { op: "with_bytes" });
            }
            let Some(scanned) = slot else {
                return Err(RegionError::BackingPanicked { op: "with_bytes" });
            };
            let after = load_seq(backing)?;
            if after == before {
                // 前后一致 ⇒ 本次读的是一份完整提交态；结构错误才是真错误。
                return scanned;
            }
        }
        // 耗尽时区分两种可见结局：最后一次原子观测仍是 odd = 写者在途；
        // 序列一直在 even 之间变化 = 持续提交（重试耗尽）。
        match last_seen {
            Some(sequence) if sequence % 2 == 1 => Err(RegionError::WriterInProgress { sequence }),
            _ => Err(RegionError::RetryExhausted { attempts }),
        }
    }
}

fn load_seq(backing: &dyn RegionBacking) -> Result<u64, RegionError> {
    match catch_unwind(AssertUnwindSafe(|| backing.load_publish_seq())) {
        Ok(Ok(seq)) => Ok(seq),
        Ok(Err(SeqError::Unsupported)) => Err(RegionError::SequenceUnavailable),
        Ok(Err(SeqError::Failed)) => Err(RegionError::SequenceUnavailable),
        Err(_) => Err(RegionError::BackingPanicked {
            op: "load_publish_seq",
        }),
    }
}

fn truncated(need: usize, got: usize) -> RegionError {
    RegionError::Truncated { need, got }
}

/// 读一次区域字节（三个入口共用的纯扫描；值面由 `V` 参数化——`Value` = 默认
/// JSON 值面，[`RawValue`] = 零拷贝旁路，两值面共享本函数，禁第二套解析器）。
///
/// `authoritative_seq`：lock-free 入口传入**已 acquire load 到的原子序列**——此时
/// header 字节 `8..16` 不参与判定（共享内存上的 8 字节普通读可撕裂，读出的 odd 是
/// 伪影而不是写者状态）。`None` = 不可变字节快照形态：无并发写者，字节即真相。
///
/// 重复 BindingId 判定为 **O(N)**（#247）：`HashSet<u32>`，容量按 count 一次预留
/// （分配面与旧 `Vec` 形态同级，时间面 O(N²)→O(N) 期望）。ID 域是无界 `u32`：
/// 位图需 512 MiB 上界或随 ID 域膨胀，稀疏分布内存反而更差，故不用 bitmap；
/// 排序对账是 O(N log N)，也不满足线性验收。随机种子 SipHash 对敌意分布稳健。
fn scan<'a, V: TlvSink<'a>>(
    bytes: &'a [u8],
    decls: &[BindingDecl],
    authoritative_seq: Option<u64>,
) -> Result<ScanOut<V>, RegionError> {
    if bytes.len() < HEADER_LEN {
        return Err(truncated(HEADER_LEN, bytes.len()));
    }
    // 布局闸：magic / major / flags 先判——任何 v1 偏移解释都在其后（#187）。
    if bytes[OFFSET_MAGIC..OFFSET_PROTOCOL] != MAGIC {
        return Err(RegionError::BadMagic);
    }
    let major = u16::from_le_bytes(
        bytes[OFFSET_PROTOCOL..OFFSET_FLAGS]
            .try_into()
            .expect("2 bytes"),
    );
    if major != PROTOCOL_VERSION {
        return Err(RegionError::UnsupportedVersion { major });
    }
    let flags = u16::from_le_bytes(
        bytes[OFFSET_FLAGS..OFFSET_PUBLISH_SEQ]
            .try_into()
            .expect("2 bytes"),
    );
    if flags != 0 {
        // v1 冻结：非 0 位意味着布局不再是 v1（不猜、不跳，显形）。
        return Err(RegionError::Malformed {
            detail: "header flags must be zero in v1",
        });
    }
    // 一致性判定权：优先用调用方给的原子序列（lock-free 形态）；不可变快照形态
    // 才解释字节 8..16（无并发写者 ⇒ 字节即真相）。
    let sequence = match authoritative_seq {
        Some(seq) => seq,
        None => u64::from_le_bytes(
            bytes[OFFSET_PUBLISH_SEQ..OFFSET_REGION_ID]
                .try_into()
                .expect("8 bytes"),
        ),
    };
    if sequence % 2 != 0 {
        return Err(RegionError::WriterInProgress { sequence });
    }
    let region_id = u32::from_le_bytes(
        bytes[OFFSET_REGION_ID..OFFSET_BINDING_COUNT]
            .try_into()
            .expect("4 bytes"),
    );
    let count = u32::from_le_bytes(
        bytes[OFFSET_BINDING_COUNT..OFFSET_INDEX_OFFSET]
            .try_into()
            .expect("4 bytes"),
    );
    let index_offset = usize::try_from(u64::from_le_bytes(
        bytes[OFFSET_INDEX_OFFSET..HEADER_LEN]
            .try_into()
            .expect("8 bytes"),
    ))
    .map_err(|_| RegionError::Malformed {
        detail: "index_offset is not representable on this target",
    })?;
    if index_offset != INDEX_OFFSET_V1 as usize {
        return Err(RegionError::Malformed {
            detail: "v1 index_offset must be 32",
        });
    }
    let count = usize::try_from(count).map_err(|_| RegionError::Malformed {
        detail: "binding_count is not representable on this target",
    })?;
    let index_end = count
        .checked_mul(ENTRY_LEN)
        .and_then(|n| n.checked_add(index_offset))
        .ok_or(RegionError::Malformed {
            detail: "index geometry overflows",
        })?;
    if bytes.len() < index_end {
        return Err(truncated(index_end, bytes.len()));
    }

    let mut out = ScanOut {
        values: Vec::new(),
        unknown_tags_skipped: 0,
        needs_resync: false,
        region_id,
        sequence,
    };
    // 重复 BindingId 检测：O(N) 期望（#247；行为不变——重复仍是结构损坏）。
    let mut seen: HashSet<u32> = HashSet::with_capacity(count);
    for i in 0..count {
        let at = index_offset + ENTRY_LEN * i;
        let e = &bytes[at..at + ENTRY_LEN];
        let binding_id = u32::from_le_bytes(
            e[ENTRY_OFFSET_BINDING_ID..ENTRY_OFFSET_KIND]
                .try_into()
                .expect("4 bytes"),
        );
        if !seen.insert(binding_id) {
            return Err(RegionError::Malformed {
                detail: "duplicate BindingId in index",
            });
        }
        let kind = u16::from_le_bytes(
            e[ENTRY_OFFSET_KIND..ENTRY_OFFSET_KIND + 2]
                .try_into()
                .expect("2 bytes"),
        );
        let off = usize::try_from(u64::from_le_bytes(
            e[ENTRY_OFFSET_OFFSET..ENTRY_OFFSET_LEN]
                .try_into()
                .expect("8 bytes"),
        ))
        .map_err(|_| RegionError::Malformed {
            detail: "segment offset is not representable on this target",
        })?;
        let len = u32::from_le_bytes(
            e[ENTRY_OFFSET_LEN..ENTRY_OFFSET_LEN + 4]
                .try_into()
                .expect("4 bytes"),
        ) as usize;
        if len == 0 {
            continue; // 未发布过：缺席而非错误（空输出**不是**删除标记）
        }
        // kind 校验（#154/#186）：kind 判定集 = 采用方声明词表；`0` = 未声明
        // （JSON 自描述语义，与 `decode_batch` 同规则）。
        if kind != 0 && !decls.iter().any(|d| d.kind.0 == kind) {
            out.unknown_tags_skipped += 1;
            out.needs_resync = true;
            continue;
        }
        // 几何校验（#165）：段不得落进 Header/Index，必须 8 字节对齐且不越界。
        if off % SEG_ALIGN != 0 {
            return Err(RegionError::Malformed {
                detail: "segment offset is not 8-byte aligned",
            });
        }
        if off < index_end {
            return Err(RegionError::Malformed {
                detail: "segment overlaps header/index",
            });
        }
        let end = off.checked_add(len).ok_or(RegionError::Malformed {
            detail: "segment end overflows",
        })?;
        let seg = bytes
            .get(off..end)
            .ok_or_else(|| truncated(end, bytes.len()))?;
        match decode_segment::<V>(seg) {
            Ok(v) => out.values.push((BindingId(binding_id), v)),
            // 整段失效（§C）：不把半解值当完整值，也不让一条坏段毁掉整区。
            Err(_) => {
                out.unknown_tags_skipped += 1;
                out.needs_resync = true;
            }
        }
    }
    Ok(out)
}

/// 解一段 TLV：必须**恰好消费整段**；任一无损性/合法性违规 ⇒ 整段失效。
/// 值面由 `V` 参数化（见 [`TlvSink`]）——逐 tag 解码住在值面 impl 内，段级
/// 循环（头解析/长度边界/整段消费/组合）只有这一份。
fn decode_segment<'b, V: TlvSink<'b>>(seg: &'b [u8]) -> Result<V, SegFault> {
    let mut values: Vec<V> = Vec::new();
    let mut cur = 0usize;
    while cur < seg.len() {
        let head = seg
            .get(cur..cur + TLV_HEADER_LEN)
            .ok_or(SegFault::Truncated)?;
        let tag = head[0];
        let len = u32::from_le_bytes(head[1..TLV_HEADER_LEN].try_into().expect("4 bytes")) as usize;
        let start = cur + TLV_HEADER_LEN;
        let end = start.checked_add(len).ok_or(SegFault::Truncated)?;
        let payload = seg.get(start..end).ok_or(SegFault::Truncated)?;
        values.push(V::from_tlv(tag, payload)?);
        cur = end;
    }
    match values.len() {
        0 => Err(SegFault::Truncated),
        1 => Ok(values.pop().expect("len checked")),
        _ => Ok(V::combine(values)),
    }
}

/// 定宽 tag（u64/i64/f64）载荷必须恰 8 字节。切片已按长度域裁剪，长度域与
/// 切片长度恒一致，检查切片长度即可。
fn fixed8(payload: &[u8]) -> Result<[u8; 8], SegFault> {
    if payload.len() != 8 {
        return Err(SegFault::BadTagLength);
    }
    payload.try_into().map_err(|_| SegFault::BadTagLength)
}

/// JSON 通道解码结果（语义与区域读侧同款）。
#[derive(Debug)]
pub struct JsonBatchRead {
    /// 已解出的补丁（未知 kind / kind 与声明不符的项缺席）。
    pub patches: Vec<Patch>,
    pub unknown_tags_skipped: u64,
    pub needs_resync: bool,
    /// 信封 `protocol_version` 不受支持：**未解释任何条目**（#187）。
    pub unsupported_version: bool,
}

/// JSON 通道解码助手：未知/畸形 `kind` ⇒ 跳过该项 + 计数 + resync 提示（其余项
/// 照常）；不支持的 `protocol_version` ⇒ 协商失败（不解释任何条目）。
/// `decls` = 采用方声明词表（[`BindingDecl`]）：kind 判定集 + 路径 `'static`
/// 回挂的唯一合法来源——未知路径 = 未知标签同款降级（计数 + 提示，不崩）。
pub fn decode_batch(batch: &Value, decls: &[BindingDecl]) -> JsonBatchRead {
    let mut out = JsonBatchRead {
        patches: Vec::new(),
        unknown_tags_skipped: 0,
        needs_resync: false,
        unsupported_version: false,
    };
    // 布局闸：版本缺失/不等值 = 信封不可解释（禁按 v1 条目语义硬解）。
    let version = batch.get("protocol_version").and_then(Value::as_u64);
    if version.and_then(|v| u16::try_from(v).ok()) != Some(PROTOCOL_VERSION) {
        out.unsupported_version = true;
        out.needs_resync = true;
        return out;
    }
    let Some(items) = batch.get("patches").and_then(Value::as_array) else {
        out.needs_resync = true;
        return out;
    };
    for item in items {
        // #135/#166：缺失/非整数/越界的 kind 不再 `unwrap_or(0)` 静默当「未声明」。
        let kind = item
            .get("kind")
            .and_then(Value::as_u64)
            .and_then(|k| u16::try_from(k).ok());
        let Some(kind) = kind else {
            out.unknown_tags_skipped += 1;
            out.needs_resync = true;
            continue;
        };
        let (Some(path), Some(value)) =
            (item.get("path").and_then(Value::as_str), item.get("value"))
        else {
            // 字段缺失 = 项畸形：与区域读侧同口径（计数 + 提示，禁整批失败）。
            out.unknown_tags_skipped += 1;
            out.needs_resync = true;
            continue;
        };
        let Some(decl) = decls.iter().find(|d| d.path == path) else {
            out.unknown_tags_skipped += 1;
            out.needs_resync = true;
            continue;
        };
        // kind 与声明不符（形状身份漂移）⇒ 跳过该项：形状不确定的值不得交付。
        if kind != 0 && kind != decl.kind.0 {
            out.unknown_tags_skipped += 1;
            out.needs_resync = true;
            continue;
        }
        out.patches.push(Patch {
            path: decl.path,
            kind: decl.kind,
            value: value.clone(),
        });
    }
    out
}
