//! 文件系统受控子集：惰性目录遍历 / 树复制 / 树删除 / 工作区临时目录。
//!
//! commons-io 对应物（调研档 2026-10-14-commons-domain-survey §三.6+§4.6 拍板，
//! P2 但已拍板全做）：对标 walkdir 684M（惰性遍历形）/fs_extra 313M（树复制）/
//! tempfile 886M（RAII 临时目录）——各取其形，坑面装甲为本域自有。内部需求先例：
//! journal 测试 m16 拍板「不引 tempfile dev-dep，std::fs 手工建删」——手搓临时
//! 目录即本域的第一消费者。
//!
//! 坑面拍板（实现前系统排查，对照表见 fsx 域性能锚（本地留存，未入库））：
//!
//! - **symlink 环**（S1 教训：walk 只认 `is_dir` 被穿透）：条目类型恒取
//!   `read_dir` 的不穿透类型（symlink 即 symlink）；跟随策略显式参数，默认不
//!   跟随（环不可达）；跟随模式全目录身份比对（Unix dev+ino / Windows
//!   canonicalize 解析路径，same-file 语义）建祖先栈，命中即 `WalkError::Loop`
//!   且不下钻，遍历继续。**有意分歧一处**：walkdir 根路径恒穿透（文档特例），本域根路
//!   径穿透性同样遵循 `follow_links`——特例即坑，一致性优先。
//! - **TOCTOU**：lstat 与使用之间条目可被并发改写——不可消除的固有权衡，装甲
//!   =全路径 fail-visible（错误显式上浮禁吞）+零缓存判定（每步现查）。
//! - **部分失败中间态**：`copy_tree` 中途首错即停，已处理量以计数显式申报
//!   （`CopyError::Partial`/`Cycle` 携带 report），禁 fs_extra 式静默半途。
//! - **落点自我嵌套**（#108）：`copy_tree` 建目录**之前**比对「解析后落点」与
//!   解析后源根（`..`/符号链接父目录一律先解析），落点等于或位于源树内即
//!   `Prepare(InvalidInput)`——否则新建的落点会成为遍历的一部分，树被复制进
//!   自己（实测表现为返回成功的错位/半截复制）。判定与建目录之间仍是 TOCTOU
//!   窗口（声明项，非 OS 沙箱）。
//! - **Windows 260 路径长度**：本域零归一零剥离（归一面在 [`crate::paths`]），
//!   verbatim `\\?\` 形态原样透传（`PathBuf::push` 保留前缀），>260 深树以
//!   verbatim 根遍历可达（集成测试实测钉死）。
//! - **只读属性文件删除失败**：Windows `FILE_ATTRIBUTE_READONLY` 历史上使
//!   `remove_file`/remove_dir_all 的 DELETE 处置 ACCESS_DENIED——近版 std 已改
//!   （RELEASES：「remove_file will now remove read-only files」，实测 1.96 直删
//!   成功），[`rm_all`] 装甲退为旧工具链/其余 PermissionDenied 面的防线：首次
//!   `PermissionDenied` 时清只读属性后重试原语恰一轮，仍败以原错误显式上浮。
//!   Unix 只读目录删除 EACCES 属 OS 语义，不自动 chmod（如实上浮，声明上限）。
//! - **临时目录同 pid 并发竞态**：命名=前缀+pid+进程内原子序号+挂钟纳秒（同
//!   进程不撞/跨进程 pid 隔离/pid 回收由纳秒兜底），创建走独占语义（Unix
//!   `DirBuilder::mode(0o700)` / Windows `create_dir`；存在即 AlreadyExists 显式
//!   上浮，瞬时竞态由原子序号根除）。**权限**：Unix 建目录即 0700（umask 只能
//!   收窄），Windows 继承 `root` 的 ACL（非用户独占 ACL 时不构成私有，如实
//!   声明）。**前缀面**：只接受安全的单文件名前缀——分隔符/`..`/`.`/绝对与前缀
//!   形式一律 `TempDirError::InvalidPrefix` 显式失败（禁静默改写），空串合法。
//!
//! **威胁模型（#252 显式化；本域不做无竞态沙箱声明）**：路径面是「检查后
//! 使用」（check-then-use）——承诺面由**独占创建原语**承担，其余检查与使用
//! 之间存在不可消除的 TOCTOU 窗口。逐项：
//!
//! - **有承诺**：临时件/临时目录=独占创建（`create_new`/`DirBuilder::create`，
//!   AlreadyExists 显式失败）；预置符号链接撞名一律显式败（`create_new` 不穿
//!   链接——既不顺着链接写，也不删除/替换预置条目，测试钉死）；walk 默认
//!   不穿 symlink（环不可达），跟随模式有身份栈环检测；`copy_tree` 拒
//!   symlink 根与解析后落进源树的落点（#108）；rename 原子替换不穿目标上的
//!   既有链接（替换的是链接条目本身，不写穿）。
//! - **无承诺（固有窗口，声明项）**：检查与使用之间目标被并发替换（`copy_tree`
//!   的落点包含性判定→`create_dir`、walk 的条目类型→使用——装甲=全路径
//!   fail-visible + 零缓存判定，窗口内行为不在承诺内）；句柄打开后的权限
//!   变化（权限以打开时刻为准）；Windows 大小写折叠（`Logs` 与 `logs` 是
//!   同一条目——本域零归一，归属判定以解析后路径为准）。
//! - **更强保证的升级路径**：目录句柄相对 API（`openat` 类 OS 平台能力，
//!   本域暂不引——需要时按平台面扩展）或由调用方收敛威胁模型（私有目录 +
//!   独占 ACL + 预先 canonicalize）。
//!
//! temp_dir_in 的候选名（前缀+pid+序号+纳秒）外部不可预测，预占名面收敛为
//! 「独占创建显式失败」；`atomic_write` 的临时件名同理（见 atomic 子模块
//! armor 头注）。
//!
//! log-embed 埋点（级别规范：正常流转=debug / 异常路径=warn；target
//! `skeleton::fsx[::phase]`，字段化/零调用点分配纪律见 lib.rs `embed_event!`
//! 注）：walk 帧=帧推进 debug（depth/排序模式）；copy 树=逐项 debug
//!（kind/items/bytes 累计）+ 部分失败 warn（copied/path/error）；tempdir=
//! Drop 清理失败走 stderr 记录（不经订阅方——Drop 不 panic 且不调任意宿主代码）。
//!
//! **埋点不影响结果**（#207）：`embed_event!` 的 panic 边界把订阅方 panic 吞成
//! 计数（`embedded_event_panic_count`），walk 迭代与 `copy_tree` 的返回值（含
//! `CopyError::Partial` 的已复制计数）不因订阅方 panic 改变。声明上限：订阅方
//! 仍在遍历/复制线程上**同步**执行（宏文档同款约束），阻塞型订阅方会拖慢操作
//! ——本域不为此另造异步/丢弃通道。
//!
//! 常驻零依赖件：纯 std，无 feature 门；错误手写同形 `Display`/`Error`
//! （text/encode 域同门风格）。
//!
//! 性能七维收窄声明（单线程 IO 域）：适用维度=①分配声明（每 entry 恰 1 个
//! 自有分配=yield 的 owned `DirEntry` 路径本体；每目录帧 +1 帧路径；排序模式
//! +1/entry 收集缓冲——std 侧 `file_name` 复制等平台内部件不归本域，锚见报告）
//! ②遍历吞吐（文件数梯度 100/1k/10k）③深度梯度；④并发曲线⑤锁⑥内存水位
//! ⑦伪共享=n/a（无锁无线程面；IO 吞吐不做平台间绝对值对标，只报本机锚）。
//! 采集器 `examples/fsx_multidim.rs`，报告：fsx 域性能锚（本地留存，未入库）。

use std::fs::{self, FileType, Metadata};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

// ── walk：惰性目录遍历 ──

/// 目录遍历失败（IO 与环分立：环带祖先路径便于诊断，禁只给 io::Error）。
#[derive(Debug)]
pub enum WalkError {
    /// 条目元数据/枚举 IO 错误（路径回传定位）。
    Io { path: PathBuf, err: io::Error },
    /// 符号链接环：`path` 与祖先 `ancestor` 文件身份相同（仅跟随模式可达）。
    Loop { path: PathBuf, ancestor: PathBuf },
}

impl std::fmt::Display for WalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalkError::Io { path, err } => write!(f, "walk {}: {err}", path.display()),
            WalkError::Loop { path, ancestor } => write!(
                f,
                "symlink loop: {} resolves to ancestor {}",
                path.display(),
                ancestor.display()
            ),
        }
    }
}

impl std::error::Error for WalkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            WalkError::Io { err, .. } => Some(err),
            WalkError::Loop { .. } => None,
        }
    }
}

/// 遍历条目：路径（借用）/深度（根=0）/不穿透文件类型/按策略解读的元数据。
#[derive(Debug, Clone)]
pub struct DirEntry {
    path: PathBuf,
    depth: usize,
    file_type: FileType,
    follow: bool,
}

impl DirEntry {
    /// 条目路径。跟随模式下符号链接条目的 file_type 为穿透后类型。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 相对根的深度：根=0，根的直接子项=1。
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// 条目类型：默认模式不穿透（symlink 即 symlink，S1 装甲）；跟随模式下
    /// 符号链接显示为穿透后类型。
    pub fn file_type(&self) -> FileType {
        self.file_type
    }

    /// 条目元数据：按遍历的跟随策略解读（跟随→`fs::metadata`；不跟随→
    /// `fs::symlink_metadata`），与 `file_type` 同语义无二次口径。
    pub fn metadata(&self) -> io::Result<Metadata> {
        if self.follow {
            fs::metadata(&self.path)
        } else {
            fs::symlink_metadata(&self.path)
        }
    }
}

/// 目录内条目排序策略（显式参数，无默认顺序承诺——OS 顺序即 Darwin 坑）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// 不排序：按 `read_dir` 原生顺序产出（最快；顺序不做任何承诺）。
    None,
    /// 按文件名排序（`OsStr` 字节序，逐目录内排序；逐目录惰性收集）。
    ByName,
}

/// 惰性目录遍历器（walkdir 形）：builder 即迭代器，首次 `next()` 才触 IO。
///
/// 深度/排序/符号链接策略全部显式参数，默认=全深度/不排序/不跟随。
///
/// # Examples
///
/// ```
/// use std_ext::fsx::{walk, Sort};
///
/// // 构造零 IO；根不存在在首次 next() 以显式错误上浮（fail-visible）。
/// let mut it = walk("definitely/missing/root").max_depth(2).sort(Sort::ByName);
/// assert!(it.next().unwrap().is_err());
/// ```
pub fn walk(root: impl AsRef<Path>) -> Walk {
    Walk {
        root: root.as_ref().to_path_buf(),
        min_depth: 0,
        max_depth: usize::MAX,
        follow: false,
        sort: Sort::None,
        state: None,
    }
}

/// 遍历器状态（`Walk` 的 builder+iterator 合一面，见 [`walk`]）。
#[derive(Debug)]
pub struct Walk {
    root: PathBuf,
    min_depth: usize,
    max_depth: usize,
    follow: bool,
    sort: Sort,
    state: Option<WalkState>,
}

impl Walk {
    /// 最大下钻深度（根=0；`max_depth(0)` 只产出根本身）。
    pub fn max_depth(mut self, depth: usize) -> Walk {
        self.max_depth = depth;
        self
    }

    /// 最小产出深度（默认 0 含根本身；`min_depth(1)` 跳过根）。
    pub fn min_depth(mut self, depth: usize) -> Walk {
        self.min_depth = depth;
        self
    }

    /// 符号链接跟随策略（默认 `false` 不穿透——S1 装甲；`true` 时启用身份
    /// 祖先栈环检测）。根路径穿透性同样遵循本策略（有意分歧 walkdir 特例）。
    pub fn follow_links(mut self, follow: bool) -> Walk {
        self.follow = follow;
        self
    }

    /// 目录内条目排序策略（默认 [`Sort::None`]）。
    pub fn sort(mut self, sort: Sort) -> Walk {
        self.sort = sort;
        self
    }

    fn next_entry(&mut self) -> Option<Result<DirEntry, WalkError>> {
        let Walk {
            root,
            min_depth,
            max_depth,
            follow,
            sort,
            state,
        } = self;
        if state.is_none() {
            match WalkState::init(root, *follow, *sort) {
                Ok((st, first)) => {
                    *state = Some(st);
                    if let Some(e) = first {
                        if e.depth >= *min_depth {
                            return Some(Ok(e));
                        }
                    }
                }
                Err(err) => {
                    // 根失败只上浮一次：置空栈状态，后续 next() 恒 None
                    *state = Some(WalkState::exhausted(*follow));
                    return Some(Err(err));
                }
            }
        }
        let st = state.as_mut().expect("state initialized above");
        loop {
            let frame = st.stack.last_mut()?;
            let raw = frame.next();
            let std_entry = match raw {
                None => {
                    st.stack.pop();
                    if st.follow {
                        st.ancestors.pop();
                    }
                    continue;
                }
                Some(Err(err)) => {
                    return Some(Err(WalkError::Io {
                        path: frame.dir_path.clone(),
                        err,
                    }));
                }
                Some(Ok(e)) => e,
            };
            let depth = frame.depth + 1;
            if depth > *max_depth {
                // 深度产出帽：越界条目既不产出也不下钻（max_depth 语义=产出帽，
                // walkdir 同语义——max_depth(0) 只产出根本身）
                continue;
            }
            // 每 entry 恰 1 次分配：clone 目录路径后 push 名字，零中间串
            let mut child = frame.dir_path.clone();
            child.push(std_entry.file_name());
            let etype = match std_entry.file_type() {
                Ok(t) => t,
                Err(err) => return Some(Err(WalkError::Io { path: child, err })),
            };
            // 跟随模式：symlink 条目解析穿透后类型（一次 stat，链接稀少成本可控）
            let resolved_ft = if *follow && etype.is_symlink() {
                match fs::metadata(&child) {
                    Ok(m) => m.file_type(),
                    Err(err) => return Some(Err(WalkError::Io { path: child, err })),
                }
            } else {
                etype
            };
            let descend = resolved_ft.is_dir();
            // 环检测只对将下钻的目录做（跟随模式）：身份与祖先栈比对
            let mut loop_hit: Option<PathBuf> = None;
            let mut identity: Option<FileIdentity> = None;
            if descend && *follow {
                match identity_of(&child) {
                    Ok(id) => {
                        if let Some((_, anc_path)) = st.ancestors.iter().find(|(aid, _)| *aid == id)
                        {
                            loop_hit = Some(anc_path.clone());
                        }
                        identity = Some(id);
                    }
                    Err(err) => return Some(Err(WalkError::Io { path: child, err })),
                }
            }
            if let Some(ancestor) = loop_hit {
                return Some(Err(WalkError::Loop {
                    path: child,
                    ancestor,
                }));
            }
            if descend {
                match DirFrame::open(&child, depth, *sort) {
                    Ok(f) => st.stack.push(f),
                    Err(err) => return Some(Err(WalkError::Io { path: child, err })),
                }
                // 埋点「遍历帧推进」：下钻目录每帧一条（深度/排序模式入字段）。
                embed_event!(debug, target: "skeleton::fsx::walk", depth = depth as u64, sort = ?sort);
                if let Some(id) = identity {
                    st.ancestors.push((id, child.clone()));
                }
            }
            let entry = DirEntry {
                path: child,
                depth,
                file_type: resolved_ft,
                follow: *follow,
            };
            if depth >= *min_depth {
                return Some(Ok(entry));
            }
        }
    }
}

impl Iterator for Walk {
    type Item = Result<DirEntry, WalkError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_entry()
    }
}

/// 文件身份（环检测祖先栈比对，same-file 语义）。Unix=dev+ino（stable
/// `MetadataExt`）；Windows=canonicalize 全链接解析后路径——卷序号/文件索引
/// 面（`windows_by_handle`）nightly-only，stable 以 canonical 路径唯一性
/// 等价替代（同一目录恒同一 canonical 路径，环判定语义不变）。
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
}

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity(PathBuf);

#[cfg(unix)]
fn identity_of(path: &Path) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let md = fs::metadata(path)?;
    Ok(FileIdentity {
        dev: md.dev(),
        ino: md.ino(),
    })
}

#[cfg(windows)]
fn identity_of(path: &Path) -> io::Result<FileIdentity> {
    fs::canonicalize(path).map(FileIdentity)
}

/// 目录读流形态：原生流（不排序）或逐目录收集后的有序序列（排序模式）。
// `Stream` 变体大（std `ReadDir` 内嵌平台缓冲 ~600B）属 std 本体尺寸；Box 化
// 会引入每目录 1 次堆分配，违模块头注①分配声明——保留栈上形态。
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
enum FrameIter {
    Stream(fs::ReadDir),
    Sorted(std::vec::IntoIter<fs::DirEntry>),
}

/// DFS 栈帧：一个打开目录的读流+其路径（owned，每目录 1 分配）+深度。
#[derive(Debug)]
struct DirFrame {
    iter: FrameIter,
    dir_path: PathBuf,
    depth: usize,
}

impl DirFrame {
    fn open(path: &Path, depth: usize, sort: Sort) -> io::Result<DirFrame> {
        let rd = fs::read_dir(path)?;
        let iter = match sort {
            Sort::None => FrameIter::Stream(rd),
            Sort::ByName => {
                let mut entries: Vec<fs::DirEntry> = rd.collect::<io::Result<Vec<_>>>()?;
                // sort_by_key 提键次数 = O(n log n) 次比较各 1 次（实测 sorted
                // walk ~+2 allocs/entry），仍优于 sort_by 每比较闭包内的
                // file_name 调用面——排序模式分配面更小
                entries.sort_by_key(|e| e.file_name());
                FrameIter::Sorted(entries.into_iter())
            }
        };
        Ok(DirFrame {
            iter,
            dir_path: path.to_path_buf(),
            depth,
        })
    }

    fn next(&mut self) -> Option<io::Result<fs::DirEntry>> {
        match &mut self.iter {
            FrameIter::Stream(rd) => rd.next(),
            FrameIter::Sorted(it) => it.next().map(Ok),
        }
    }
}

#[derive(Debug)]
struct WalkState {
    stack: Vec<DirFrame>,
    /// 跟随模式的身份+路径祖先栈（与 DFS 栈同构；根身份在初始化时压入）。
    ancestors: Vec<(FileIdentity, PathBuf)>,
    follow: bool,
}

impl WalkState {
    /// 初始化：根元数据分类（lstat 一次，跟随模式 symlink 根再 stat 一次），
    /// 目录根开帧并压入身份。根 IO 失败=遍历终止错误。
    fn init(
        root: &Path,
        follow: bool,
        sort: Sort,
    ) -> Result<(WalkState, Option<DirEntry>), WalkError> {
        let io_err = |err: io::Error| WalkError::Io {
            path: root.to_path_buf(),
            err,
        };
        let md = fs::symlink_metadata(root).map_err(io_err)?;
        let etype = md.file_type();
        let resolved_ft = if follow && etype.is_symlink() {
            fs::metadata(root).map_err(io_err)?.file_type()
        } else {
            etype
        };
        let first = DirEntry {
            path: root.to_path_buf(),
            depth: 0,
            file_type: resolved_ft,
            follow,
        };
        if !resolved_ft.is_dir() {
            // 根非目录：只产出根本身（跟随策略一致语义：symlink 根不穿透）
            return Ok((WalkState::exhausted(follow), Some(first)));
        }
        let frame = DirFrame::open(root, 0, sort).map_err(io_err)?;
        let mut st = WalkState {
            stack: vec![frame],
            ancestors: Vec::new(),
            follow,
        };
        if follow {
            let id = identity_of(root).map_err(io_err)?;
            st.ancestors.push((id, root.to_path_buf()));
        }
        Ok((st, Some(first)))
    }

    fn exhausted(follow: bool) -> WalkState {
        WalkState {
            stack: Vec::new(),
            ancestors: Vec::new(),
            follow,
        }
    }
}

// ── copy_tree：树复制（部分失败中间态显式）──

/// 树内符号链接处理策略（显式参数，禁平台隐式择一）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymlinkPolicy {
    /// 穿透复制：链接目标内容以常规文件/目录落入目标树（遍历走环检测）。
    Follow,
    /// 保链复制：**保留 raw link text**——`read_link` 原文在目标树同相对位置
    /// 重建，不保证解析后指向同一对象（gh-297 D1）。树内相对链接在拓扑对应
    /// 时自然解析到目标树自己的对应件；外部相对/绝对链接按目标落点重新解析，
    /// 可能指向不同对象。悬空链接 Unix 原样保留；Windows 保链需可解析出目标
    /// 类型，悬空显式报错（平台差异如实申报）；含 `..` 的相对 raw text
    /// 同面——Win32 不解析该形态（`InvalidFilename`）⇒ 显式报错（gh-297
    /// D1 申报面）。需要「重写相对目标保持
    /// resolved identity」属另一策略，不改变本语义。
    Preserve,
}

/// 树复制报告：已处理量计数（成功返回值/部分失败错误均携带=中间态显式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyReport {
    /// 已创建目录数（含目标根）。
    pub dirs: usize,
    /// 已复制常规文件数。
    pub files: usize,
    /// 已重建链接数（仅 `Preserve` 策略）。
    pub symlinks: usize,
    /// 已复制文件字节总数（`fs::copy` 返回值累加）。
    pub bytes: u64,
}

/// 树复制失败（首错即停；部分失败携已处理计数=中间态显式，禁静默半途）。
#[derive(Debug)]
pub enum CopyError {
    /// 复制未开始（源检查/目标根创建失败）：零中间态。
    Prepare { path: PathBuf, err: io::Error },
    /// 复制中途条目失败（IO）：`report` 为已处理量快照。
    Partial {
        report: CopyReport,
        path: PathBuf,
        err: io::Error,
    },
    /// 跟随模式命中符号链接环：`report` 为已处理量快照，环祖先回传诊断。
    Cycle {
        report: CopyReport,
        path: PathBuf,
        ancestor: PathBuf,
    },
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CopyError::Prepare { path, err } => {
                write!(f, "copy prepare {}: {err}", path.display())
            }
            CopyError::Partial { path, err, .. } => {
                write!(
                    f,
                    "copy failed at {} (partial tree left behind): {err}",
                    path.display()
                )
            }
            CopyError::Cycle { path, ancestor, .. } => write!(
                f,
                "copy hit symlink loop: {} resolves to ancestor {} (partial tree left behind)",
                path.display(),
                ancestor.display()
            ),
        }
    }
}

impl std::error::Error for CopyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CopyError::Prepare { err, .. } | CopyError::Partial { err, .. } => Some(err),
            CopyError::Cycle { .. } => None,
        }
    }
}

/// 递归复制目录树 `src` → `dst`（首错即停，中间态以计数显式申报）。
///
/// 语义：`dst` 必须不存在（`create_dir` 独占语义，已存在显式报错——调用方
/// 自行选择落点）；空目录照建；文件复制=`std::fs::copy` 本体语义（权限保留，
/// 时间戳不承诺）；元数据面不额外保留（声明上限，需要时调用方后续补）。
/// 遍历按文件名排序（`Sort::ByName`）——部分失败的报错点确定可复现。
///
/// 根语义（#120）：`src` 必须是真实目录——**符号链接根一律
/// `Prepare(InvalidInput)`**（两策略同面）。理由：`Preserve` 下 walker 把根当
/// 链接、`min_depth(1)` 把整棵树丢掉 ⇒ 假成功的空复制；`Follow` 下「根即目录」
/// 也会与穿透语义混淆。需要穿链接请先 `canonicalize` 出真实目录再传。根非目录
/// （常规文件等）同为 `Prepare(InvalidInput)`。
///
/// 落点包含关系（#108）：`dst` 解析后**等于或位于** `src` 内一律
/// `Prepare(InvalidInput)`——判定用 `canonicalize(源根)` 与「解析后的目标父 +
/// 目标叶子」，`..` 与符号链接父目录一视同仁（词面前缀会被两者骗过）。否则
/// 新建的 `dst` 会成为 `src` 遍历的一部分，树被复制进自己（实测 `Sort::ByName`
/// 的逐目录快照会把它压成「返回成功的错位/半截复制」，同样是坏结果）。判定与
/// 建目录之间仍有 TOCTOU 窗口：本检查是纵深防御，**不是** OS 级沙箱。
///
/// Preserve 语义（gh-297 D1）：**保留 raw link text**，不保证解析后指向同一
/// 对象——树内相对链接拓扑对应时自然保留；外部相对/绝对链接按目标落点重新
/// 解析，可能指向不同对象（行为矩阵钉面：`tests/fsx_symlink_preserve.rs`）。
///
/// 元数据矩阵（gh-297 D4）：文件=内容 + `std::fs::copy` 权限语义；目录只
/// 创建（不复制源目录 mode/ACL/owner/timestamps）；owner/ACL/timestamps/
/// xattrs/hardlink identity 一律不保留；`Follow` 拷目标内容、`Preserve` 保
/// raw link text。部分失败保留已处理前缀、**不自动回滚**——残留目标树由
/// 调用方 [`rm_all`]（dst）收尾。
///
/// # Examples
///
/// ```no_run
/// use std_ext::fsx::{copy_tree, SymlinkPolicy};
///
/// let report = copy_tree("src/tree", "dst/tree", SymlinkPolicy::Preserve).unwrap();
/// println!("{} files, {} bytes", report.files, report.bytes);
/// ```
pub fn copy_tree(
    src: impl AsRef<Path>,
    dst: impl AsRef<Path>,
    links: SymlinkPolicy,
) -> Result<CopyReport, CopyError> {
    let result = copy_tree_inner(src.as_ref(), dst.as_ref(), links);
    // 埋点「部分失败」：首错即停的中间态一条 warn（已复制计数/定位/错误原文；
    // Cycle 环=调用方确定性错误走返回值面，不埋）。多返回点收口单点。
    #[cfg(feature = "log-embed")]
    if let Err(CopyError::Partial { report, path, err }) = &result {
        embed_event!(
            warn,
            target: "skeleton::fsx::copy",
            copied = (report.dirs + report.files + report.symlinks) as u64,
            path = %path.display(),
            error = %err
        );
    }
    result
}

/// [`copy_tree`] 本体（包装层只挂部分失败埋点；路径零二次分配）。
fn copy_tree_inner(src: &Path, dst: &Path, links: SymlinkPolicy) -> Result<CopyReport, CopyError> {
    // 根符号链接显式拒绝（两策略同面）：Preserve 下 walk 把根当链接、min_depth(1)
    // 把整棵树丢光 ⇒ 假成功的空复制；Follow 下「根即目录」契约被穿透语义混同。
    // 根解析归一由调用方先 canonicalize。lstat 与 walk 之间的根替换属固有权衡
    // （模块 TOCTOU 声明项）。
    let src_md = fs::symlink_metadata(src).map_err(|err| CopyError::Prepare {
        path: src.to_path_buf(),
        err,
    })?;
    if src_md.file_type().is_symlink() {
        return Err(CopyError::Prepare {
            path: src.to_path_buf(),
            err: io::Error::new(
                io::ErrorKind::InvalidInput,
                "source is a symlink; copy_tree requires a real directory",
            ),
        });
    }
    if !src_md.is_dir() {
        return Err(CopyError::Prepare {
            path: src.to_path_buf(),
            err: io::Error::new(io::ErrorKind::InvalidInput, "source is not a directory"),
        });
    }
    // 落点包含关系（#108）：目标解析进源树内 ⇒ 建目录后它成为遍历的一部分，
    // 树被复制进自己。实测（`Sort::ByName` 的逐目录快照）表现为「返回成功的
    // 错位/半截复制」而非无限层增长——两种都不可接受，一律在建目录前拒绝。
    reject_dst_inside_src(src, dst)?;
    fs::create_dir(dst).map_err(|err| CopyError::Prepare {
        path: dst.to_path_buf(),
        err,
    })?;
    let mut report = CopyReport {
        dirs: 1,
        files: 0,
        symlinks: 0,
        bytes: 0,
    };
    let follow = matches!(links, SymlinkPolicy::Follow);
    let walker = walk(src)
        .sort(Sort::ByName)
        .follow_links(follow)
        .min_depth(1);
    for item in walker {
        let entry = match item {
            Ok(e) => e,
            Err(WalkError::Io { path, err }) => {
                return Err(CopyError::Partial { report, path, err });
            }
            Err(WalkError::Loop { path, ancestor }) => {
                return Err(CopyError::Cycle {
                    report,
                    path,
                    ancestor,
                });
            }
        };
        // walk 产物恒在 src 下；相对片段映射到 dst 侧（拼一次，零中间串）
        let rel = entry
            .path()
            .strip_prefix(src)
            .expect("walk yields only entries under root");
        let target = dst.join(rel);
        let ft = entry.file_type();
        if ft.is_dir() {
            fs::create_dir(&target).map_err(|err| CopyError::Partial {
                report,
                path: target,
                err,
            })?;
            report.dirs += 1;
            // 埋点「树复制逐项」：kind/累计 items/bytes（调试定位复制进度面）。
            embed_event!(debug, target: "skeleton::fsx::copy", kind = "dir", items = (report.dirs + report.files + report.symlinks) as u64, bytes = report.bytes);
        } else if ft.is_symlink() {
            // 仅 Preserve 策略可达（Follow 模式 file_type 为穿透后类型）
            copy_link(entry.path(), &target).map_err(|err| CopyError::Partial {
                report,
                path: target,
                err,
            })?;
            report.symlinks += 1;
            embed_event!(debug, target: "skeleton::fsx::copy", kind = "symlink", items = (report.dirs + report.files + report.symlinks) as u64, bytes = report.bytes);
        } else {
            let n = fs::copy(entry.path(), &target).map_err(|err| CopyError::Partial {
                report,
                path: target,
                err,
            })?;
            report.files += 1;
            report.bytes += n;
            embed_event!(debug, target: "skeleton::fsx::copy", kind = "file", items = (report.dirs + report.files + report.symlinks) as u64, bytes = report.bytes);
        }
    }
    Ok(report)
}

/// 目标落点必须在源树之外（#108）：`create_dir(dst)` 之前比对**解析后**位置。
///
/// 词面前缀不够：`..` 与符号链接父目录能把树外的字符串解析进树内。判定 =
/// `canonicalize(源根)` vs `canonicalize(目标父) + 目标叶子`（目标契约上不存
/// 在，故只解析父；已存在的目标由 `create_dir` 独占语义报 AlreadyExists）。
/// 判定与建目录之间仍是 TOCTOU 窗口——这是纵深防御，不是 OS 沙箱（同根符号
/// 链接检查的权衡声明）。
fn reject_dst_inside_src(src: &Path, dst: &Path) -> Result<(), CopyError> {
    let Some(leaf) = dst.file_name() else {
        // 无叶子（根/`..` 等）：create_dir 必 AlreadyExists，无递归面
        return Ok(());
    };
    let parent = match dst.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    // 目标父不可解析（不存在/无权限）：此路不建目录、不复制，失败面留给随后的
    // create_dir（它在同一父上落位并把原因显式上浮）——不在本函数另造错误面。
    let Ok(parent_real) = fs::canonicalize(parent) else {
        return Ok(());
    };
    let src_real = fs::canonicalize(src).map_err(|err| CopyError::Prepare {
        path: src.to_path_buf(),
        err,
    })?;
    let resolved = parent_real.join(leaf);
    if resolved.starts_with(&src_real) {
        return Err(CopyError::Prepare {
            path: dst.to_path_buf(),
            err: io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "destination resolves to {} inside source tree {}; refusing to copy a tree into itself",
                    resolved.display(),
                    src_real.display()
                ),
            ),
        });
    }
    Ok(())
}

/// 保链复制：Unix `symlink(target)` 原样重建（悬空照留）；Windows 需解析出
/// 目标类型选 `symlink_dir`/`symlink_file`（悬空与 `..`-相对 raw text 显式
/// 报错——平台差异申报面：Win32 不解析含 `..` 的链接目标
/// `InvalidFilename`，gh-297 D1）。
fn copy_link(link: &Path, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let dest = fs::read_link(link)?;
        std::os::unix::fs::symlink(dest, target)
    }
    #[cfg(windows)]
    {
        let dest = fs::read_link(link)?;
        if fs::metadata(link)?.file_type().is_dir() {
            std::os::windows::fs::symlink_dir(dest, target)
        } else {
            std::os::windows::fs::symlink_file(dest, target)
        }
    }
}

// ── rm_all：树/文件删除（Windows 只读装甲）──

/// 删除失败（路径回传定位；错误本体透传 std，禁吞禁包装）。
#[derive(Debug)]
pub struct RmError {
    pub path: PathBuf,
    pub err: io::Error,
}

impl std::fmt::Display for RmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rm {}: {}", self.path.display(), self.err)
    }
}

impl std::error::Error for RmError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.err)
    }
}

/// 删除文件或整棵目录树。
///
/// 引擎=std 硬化原语（`remove_dir_all` 的 CVE-2022-21658 相对父目录打开防
/// 护+Windows DELETE_PENDING 等待语义），本函数只加 Windows 只读属性装甲：
/// 首次 `PermissionDenied` 时清只读属性后重试恰一轮，仍败以原错误上浮。
/// Unix 只读目录 EACCES 属 OS 语义如实上浮（不自动 chmod，声明上限）。
///
/// # Examples
///
/// ```no_run
/// use std_ext::fsx::rm_all;
///
/// rm_all("dst/tree").unwrap();
/// ```
pub fn rm_all(path: impl AsRef<Path>) -> Result<(), RmError> {
    fn once(p: &Path) -> io::Result<()> {
        match fs::remove_file(p) {
            Ok(()) => return Ok(()),
            // 缺失=终态错误显式上浮；目录/其余失败分流到树删除
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(_) => {}
        }
        fs::remove_dir_all(p)
    }
    let path = path.as_ref();
    let first = match once(path) {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    #[cfg(windows)]
    {
        // 只读装甲：首次 PermissionDenied 清只读属性后重试恰一轮，仍败以原
        // 错误上浮（装甲本身失败同样回落原错误——best-effort，禁吞）
        if first.kind() == io::ErrorKind::PermissionDenied
            && clear_readonly_tree(path).is_ok()
            && once(path).is_ok()
        {
            return Ok(());
        }
    }
    Err(RmError {
        path: path.to_path_buf(),
        err: first,
    })
}

/// 清除 `path` 自身及树内后代的只读属性（`symlink_metadata` 判类型：不穿
/// symlink，故环不可达）。
///
/// 迭代式（显式工作栈，**每层不占一个 Rust 调用帧**）：深树触发本装甲时不会
/// 以栈溢出代替清理失败；`read_dir` 迭代器只在单轮内持有，不跨深度累积打开的
/// 目录句柄。首个遍历/元数据/权限错误原样上浮（遍历序按 LIFO 工作栈，不承诺与
/// 递归版同序）。
#[cfg(windows)]
fn clear_readonly_tree(path: &Path) -> io::Result<()> {
    let mut pending: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(current) = pending.pop() {
        let md = fs::symlink_metadata(&current)?;
        if md.file_type().is_dir() {
            for entry in fs::read_dir(&current)? {
                pending.push(entry?.path());
            }
        }
        if md.permissions().readonly() {
            // 只清只读位、其余权限位保持（装甲本意；clippy 建议的整模式重写会
            // 连带改写其他属性位，非本函数语义）
            #[allow(clippy::permissions_set_readonly_false)]
            {
                let mut perm = md.permissions();
                perm.set_readonly(false);
                fs::set_permissions(&current, perm)?;
            }
        }
    }
    Ok(())
}

// ── temp_dir_in：工作区临时目录（RAII+并发唯一）──

/// 进程内临时目录命名序号（同 pid 并发竞态的根除面：进程内恒新）。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 生成临时目录候选名：`{prefix}{pid}-{seq:012x}{nanos:x}`（纯函数，可测）。
/// pid 十进制段保进程隔离可观测；进程内原子序号根除同 pid 并发竞态；纳秒
/// 兜底 pid 回收复用。
fn unique_temp_name(prefix: &str) -> String {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{prefix}{}-{seq:012x}{nanos:x}", std::process::id())
}
/// 临时目录创建失败（#182）：前缀非法与 IO 失败显式分立（前缀错误可诊断，不被
/// IO 噪音吞掉）。
#[derive(Debug)]
pub enum TempDirError {
    /// `prefix` 不是安全的单文件名前缀（`Path::join` 语义下会改变目录层级或根锚）。
    InvalidPrefix {
        /// 原始前缀（诊断用）。
        prefix: String,
        /// 拒绝原因（静态串，错误面不再分配）。
        reason: &'static str,
    },
    /// 目录创建 IO 失败（原错误透传）。
    Io(io::Error),
}

impl std::fmt::Display for TempDirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TempDirError::InvalidPrefix { prefix, reason } => {
                write!(f, "invalid temp dir prefix {prefix:?}: {reason}")
            }
            TempDirError::Io(err) => write!(f, "temp dir create failed: {err}"),
        }
    }
}

impl std::error::Error for TempDirError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TempDirError::Io(err) => Some(err),
            TempDirError::InvalidPrefix { .. } => None,
        }
    }
}

impl From<io::Error> for TempDirError {
    fn from(err: io::Error) -> Self {
        TempDirError::Io(err)
    }
}

/// 类型化错误 → `io::Error`：既有 `io::Result` 调用点的 `?` 零改动；前缀错误
/// kind=`InvalidInput` 且原错误可 `downcast_ref` 回去（不丢类型）。
impl From<TempDirError> for io::Error {
    fn from(err: TempDirError) -> io::Error {
        match err {
            TempDirError::Io(err) => err,
            other => io::Error::new(io::ErrorKind::InvalidInput, other),
        }
    }
}

/// 前缀校验：拼接结果必须恰是 `root` 下的**一个普通名字**（`Path::components`
/// 单 `Normal` 分量），故 `..`/`.`/分隔符/绝对与前缀形式全部拒绝；空串合法
/// （拼接结果仍是单个名字）。
///
/// 盘符/UNC/verbatim 拒绝是**平台无关**的（gh-297 D3）：裸 `C:`/`C:relative`
/// 在 Unix 是合法文件名、在 Windows 是 prefix 组件——host `Path` 语义分叉会让
/// 同一输入两平台结论不同，故在分隔符拒绝之外加显式 ASCII 盘符前缀检查
/// （`^[A-Za-z]:`），两端同一矩阵显式 `InvalidPrefix`，不静默改写。
fn validate_prefix(prefix: &str) -> Result<(), TempDirError> {
    let invalid = |reason| TempDirError::InvalidPrefix {
        prefix: prefix.to_owned(),
        reason,
    };
    // 反斜杠在 Unix 是合法文件名字符，但前缀面跨平台一致更可预测：一并拒绝
    if prefix.contains('/') || prefix.contains('\\') {
        return Err(invalid("contains a path separator"));
    }
    // ASCII 盘符前缀（`C:`/`C:relative` 形）平台无关拒绝（doc 见上）
    let bytes = prefix.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(invalid("contains a Windows drive prefix"));
    }
    let mut components = Path::new(prefix).components();
    match (components.next(), components.next()) {
        (None, None) | (Some(std::path::Component::Normal(_)), None) => Ok(()),
        _ => Err(invalid("is not a single filename component")),
    }
}

/// Drop 兜底清理的诊断策略（#331）：实例级 opt-out，默认保持 fail-visible。
/// 只作用于 [`TempDir`] 的 Drop 兜底路径；显式清理通道（[`TempDir::close`]/
/// [`TempDir::close_detailed`]）永远严格——无论策略为何，显式清理失败一律
/// 经 `Result` 返回（策略不管显式路径）。
#[derive(Debug, PartialEq, Eq)]
pub enum DropCleanupDiagnostics {
    /// 默认：非 NotFound 的 Drop 清理失败写 stderr（#183 围栏内：写失败忽略、
    /// 上报器 panic 收容；不经 libtest capture——测试要断言清理结果请用
    /// [`TempDir::close_detailed`]，别依赖析构日志）。NotFound 仍幂等静默
    /// （gh-332）。
    Stderr,
    /// 静默：抑制**本实例**的 Drop 失败诊断——清理动作照跑、失败不转成功、
    /// 不影响其它实例。选择 Silent 即放弃该实例的 Drop 失败可见性：需要恢复
    /// 残留、分类错误或补救，必须显式调用 [`TempDir::close_detailed`]。
    Silent,
}

/// RAII 临时目录：Drop 即删树；真失败 fail-visible 记录到 stderr 而非 panic
/// （与 memgov LeakGuard 风格对齐），根目录已被采用方先行删除（或 Windows
/// AV 竞态删空）时兜底按「已清理」幂等收场（NotFound 不报）；需要清理结果
/// 用 [`TempDir::close`]（严格通道：NotFound 照报）。已确认无害的个别场景
/// 可用 [`TempDir::with_drop_diagnostics`] 对**单个实例**静音（#331）——
/// 不提供 env/进程级开关（零依赖库不吃进程级粘性配置，也不允许一个测试
/// 模块静音同进程其它实例的真实故障）。
///
/// 落点由调用方给定（对齐产物红线：禁系统 TEMP，工作区 target/ 下自选根）。
#[derive(Debug)]
pub struct TempDir {
    path: PathBuf,
    armed: bool,
    drop_diagnostics: DropCleanupDiagnostics,
}

impl TempDir {
    /// 临时目录路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 显式清理（消费 self，删除结果可见）；Drop 为兜底（错误只记录）。
    ///
    /// 失败语义（gh-297 D2）：本方法**消费句柄**——失败后不会由 Drop 自动
    /// 二次清理；返回的 `io::Error` 不携带定位路径，调用方需**预先保存**
    /// [`TempDir::path`] 才能人工恢复残留。要拿回 path+原始错误用
    /// [`TempDir::close_detailed`]。
    pub fn close(self) -> io::Result<()> {
        self.close_detailed().map_err(|e| e.err)
    }

    /// [`TempDir::close`] 的详细版：失败返回完整 [`RmError`]（`path` 定位 +
    /// 原始 `io::Error` source），残留树可直接人工恢复；成功=树已删净。
    ///
    /// 同样**消费句柄**且失败不自动重试（gh-297 D2）——恢复动作归调用方：
    /// 修复失败原因（解除句柄占用/恢复权限）后对 `err.path` 重跑 [`rm_all`]。
    pub fn close_detailed(mut self) -> Result<(), RmError> {
        // Disarm the fallback before performing the explicit, fallible cleanup.
        // No mem::forget: ownership and the PathBuf allocation are released normally.
        self.armed = false;
        rm_all(&self.path)
    }

    /// 设置**本实例** Drop 兜底的诊断策略（builder 形，消费并返回 `self`）。
    /// 缺省 [`DropCleanupDiagnostics::Stderr`]，仅在确认某实例的清理失败无害
    /// 时显式 opting-out。
    ///
    /// 语义边界（#331）：只抑制本实例 Drop 路径的诊断输出——清理动作照跑、
    /// 失败不转成功、对其它 `TempDir` 实例零影响；[`TempDir::close`]/
    /// [`TempDir::close_detailed`] 的严格语义不受策略影响（失败照经 `Result`
    /// 返回）。
    pub fn with_drop_diagnostics(mut self, policy: DropCleanupDiagnostics) -> Self {
        self.drop_diagnostics = policy;
        self
    }
}

/// 在 `root` 下以 `prefix` 命名创建唯一的**私有**临时目录（调研档 §4.6 拍板
/// API 形；命名/竞态/权限语义见模块头注）。
///
/// `prefix` 必须是安全的单文件名前缀：含路径分隔符（`/`、`\`）、父/当前目录
/// 组件（`..`、`.`）、绝对、盘符/UNC/verbatim 前缀形式（**平台无关**拒绝——
/// Unix 下的裸 `C:`/`C:relative` 同表 [`TempDirError::InvalidPrefix`]）一律
/// [`TempDirError::InvalidPrefix`] 显式失败（禁静默改写——改写会造出撞名）；
/// 空前缀合法（拼接结果仍是 `root` 下的一个普通名字）。要拼任意路径面请直接
/// 用 [`Path::join`]。
///
/// 权限：Unix 建目录即 `0700`（umask 只能收窄）；Windows 沿用 `root` 的 ACL
/// 继承——`root` 非本用户独占 ACL 时不构成私有（如实声明）。
///
/// # Examples
///
/// ```no_run
/// use std_ext::fsx::temp_dir_in;
///
/// let tmp = temp_dir_in("target/tmp", "myapp-").unwrap();
/// std::fs::write(tmp.path().join("scratch.txt"), b"x").unwrap();
/// drop(tmp); // RAII：Drop 即删树
/// ```
pub fn temp_dir_in(root: impl AsRef<Path>, prefix: &str) -> Result<TempDir, TempDirError> {
    validate_prefix(prefix)?;
    let path = root.as_ref().join(unique_temp_name(prefix));
    // 独占创建（不打存在性预检=无 TOCTOU 窗口）：存在即 AlreadyExists 显式
    // 上浮（同名撞车被进程内原子序号根除，重试环属死代码；跨进程由 pid 段隔离）
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&path)?;
    Ok(TempDir {
        path,
        armed: true,
        drop_diagnostics: DropCleanupDiagnostics::Stderr,
    })
}

fn report_tempdir_cleanup_failure_to(writer: &mut impl Write, path: &Path, err: &io::Error) {
    // Formatting and writing are both fallible. Never let a diagnostic turn Drop
    // into a panic, especially while another panic is already unwinding.
    let _ = writeln!(
        writer,
        "fsx: TempDir cleanup failed at {}: {err}",
        path.display()
    );
}

fn report_tempdir_cleanup_failure(path: &Path, err: &io::Error) {
    let stderr = io::stderr();
    let mut writer = stderr.lock();
    report_tempdir_cleanup_failure_to(&mut writer, path, err);
}

/// Drop 诊断的围栏：上报器自身 panic（自定义 `Write`/`Display` 实现失控）同样
/// 不许逃出析构——既有 unwind 中逃出的 panic 会把 best-effort 清理变成 abort
/// （#183）。`panic=abort` 档 `catch_unwind` 拦不住，属进程策略而非本围栏面。
fn contain_drop_report(report: impl FnOnce()) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(report));
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Err(failure) = rm_all(&self.path) {
            // Root already gone (adopter pre-clean, Windows AV race) reads as
            // already-cleaned: the fallback goes silent on NotFound only, so
            // real failures keep reporting. close() stays strict (gh-332).
            if failure.err.kind() == io::ErrorKind::NotFound {
                return;
            }
            // #331: instance-level opt-out mutes only the diagnostic; the
            // cleanup already ran and explicit close channels stay strict.
            if self.drop_diagnostics == DropCleanupDiagnostics::Silent {
                return;
            }
            // Drop is strictly best-effort: no host tracing subscriber, no
            // infallible stderr macro, and no reporter panic may escape.
            let (path, err) = (&self.path, &failure.err);
            contain_drop_report(|| report_tempdir_cleanup_failure(path, err));
        }
    }
}

#[cfg(test)]
mod tempdir_drop_reporting_tests {
    use super::*;
    use std::io;

    struct BrokenWriter;

    impl Write for BrokenWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "injected stderr failure",
            ))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "injected stderr failure",
            ))
        }
    }

    #[test]
    fn cleanup_diagnostic_write_failure_does_not_replace_unwind() {
        let primary = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut writer = BrokenWriter;
            report_tempdir_cleanup_failure_to(
                &mut writer,
                Path::new("injected-tempdir"),
                &io::Error::other("injected cleanup failure"),
            );
            panic!("primary application panic");
        }));

        let payload = primary.expect_err("the original application panic must propagate");
        assert_eq!(
            payload.downcast_ref::<&'static str>(),
            Some(&"primary application panic"),
            "diagnostic I/O failure must not trigger a second panic"
        );
    }

    /// #183：上报器本身 panic（issue 的 "test reporter that panics" 面）也必须被
    /// 围栏收容——析构路径里逃出的 panic 会 abort（既有 unwind 时必 abort）。
    #[test]
    fn drop_report_panic_is_contained() {
        contain_drop_report(|| panic!("injected reporter panic"));
    }
}

// ── atomic_write：崩溃安全原子写（子模块自带 armor 头注）──

mod atomic;
pub use atomic::{AtomicWritePolicy, atomic_write, atomic_write_with};

#[cfg(test)]
mod tests;
