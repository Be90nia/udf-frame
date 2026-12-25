//! `PooledHandle` / `SharedPooled` 生命周期安全包装（契约 §2.4、§8.3、§10.1）。
//!
//! 所有包装最终都归结到 `PooledHandleCore` 的 `Drop`：池策略与 `pool_open` 原子
//! 标志在执行器首次 `close` 同一事务内翻转，确保 close 之后释放的最后一份引用
//! 严格按 [`ClosePoolPolicy`] 回池或 `detach` 销毁。

use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::objpool::Owned;

use super::{ClosePoolPolicy, SliceError, SliceHandle};

pub(crate) struct PoolPolicyShared {
    pub(crate) policy: ClosePoolPolicy,
    pub(crate) pool_open: AtomicBool,
}

pub(crate) struct PooledHandleCore<T> {
    owned: Option<Owned<T>>,
    policy_shared: Arc<PoolPolicyShared>,
}

impl<T> PooledHandleCore<T> {
    pub(crate) fn new(owned: Owned<T>, policy_shared: Arc<PoolPolicyShared>) -> Self {
        Self {
            owned: Some(owned),
            policy_shared,
        }
    }
}

impl<T> Drop for PooledHandleCore<T> {
    fn drop(&mut self) {
        let Some(owned) = self.owned.take() else {
            return;
        };
        let open = self.policy_shared.pool_open.load(Ordering::Acquire);
        if !open && self.policy_shared.policy == ClosePoolPolicy::DropOnReturn {
            let raw: T = owned.detach();
            drop(raw);
        } else {
            drop(owned);
        }
    }
}

fn owned_ref<T>(slot: &Option<Owned<T>>) -> &T {
    match slot.as_ref() {
        Some(o) => o,
        None => unreachable!("owned slot is only taken during Drop"),
    }
}

fn owned_mut<T>(slot: &mut Option<Owned<T>>) -> &mut T {
    match slot.as_mut() {
        Some(o) => o,
        None => unreachable!("owned slot is only taken during Drop"),
    }
}

fn resolve_on<T: AsRef<[u8]>>(value: &T, h: SliceHandle) -> Result<&[u8], SliceError> {
    h.get(<T as AsRef<[u8]>>::as_ref(value))
}

/// 单所有者池包装句柄（实现 `Deref` 与 `DerefMut`）。
///
/// 归还策略绑定构造它的执行器 [`ClosePoolPolicy`]：
/// - `RetainIdle`：无论执行器是否 close，最后释放时按池既有 `drop_handle` 规则入池或溢出丢弃。
/// - `DropOnReturn`：执行器 close 前正常回池；close 后延迟释放的句柄走 `Owned::detach`
///   释放宇宙配额后直接销毁对象 `T`，绝不进池 idle、绝不二次释放宇宙配额。
///
/// `Deref` 得到的是池内对象本身；本包装层绝不手动调用 `ByteBudget::try_take`/`give_back`
/// 或池内部 `release`，字节账完全由池自身管理。
#[must_use = "丢弃句柄会立即按策略归还或销毁对象"]
pub struct PooledHandle<T>(PooledHandleCore<T>);

impl<T> PooledHandle<T> {
    pub(crate) fn from_core(core: PooledHandleCore<T>) -> Self {
        Self(core)
    }

    /// 转为跨任务共享句柄（`Arc<PooledHandleCore<T>>` 所有权包装，零对象拷贝）。
    pub fn share(self) -> SharedPooled<T> {
        SharedPooled(Arc::new(self.0))
    }

    /// 只读区间解析：先按底层缓冲真实长度校验 `SliceHandle`，再返回只读切片。
    ///
    /// backing 长度由底层对象 `AsRef<[u8]>::len()` 的真实长度提供，本接口不接收调用方传入的
    /// `backing_len` 参数，从签名层面杜绝调用方谎报长度绕过边界校验。
    pub fn resolve_slice(&self, h: SliceHandle) -> Result<&[u8], SliceError>
    where
        T: AsRef<[u8]>,
    {
        resolve_on(owned_ref(&self.0.owned), h)
    }
}

impl<T> Deref for PooledHandle<T> {
    type Target = T;

    fn deref(&self) -> &T {
        owned_ref(&self.0.owned)
    }
}

impl<T> DerefMut for PooledHandle<T> {
    fn deref_mut(&mut self) -> &mut T {
        owned_mut(&mut self.0.owned)
    }
}

/// 跨任务共享池句柄（仅 `Deref<Target = T>`，绝不实现 `DerefMut`）。
///
/// 内部为 `Arc<PooledHandleCore<T>>`：只有**最后一个** `SharedPooled` 引用归零
/// 才触发 `PooledHandleCore` 的 `Drop` 并按策略回池或销毁。持有期间对象绝不回池，
/// 因此不会被其他借用者从池中取走覆写。
///
/// **非深层不可变声明**：本类型只保证外层不提供 `&mut T`。若 `T` 内部含
/// `Mutex`/`RwLock`/`Atomic*` 等内部可变性，多个闭包同时持有 `SharedPooled`
/// 仍可能看到彼此的内部状态写入——业务并发协议由调用方负责，并非「共享即深层不可变」。
///
/// **内存安全提示**：外部持有期间对象不在池 idle 中，不占 `ByteBudget`（池内 idle
/// 字节预算）的 `held` 字节，但仍占用池宇宙 `max` 配额与真实物理内存 RSS。
#[must_use = "丢弃句柄会减少共享引用计数"]
pub struct SharedPooled<T>(Arc<PooledHandleCore<T>>);

impl<T> SharedPooled<T> {
    pub(crate) fn from_owned(owned: Owned<T>, policy_shared: Arc<PoolPolicyShared>) -> Self {
        Self(Arc::new(PooledHandleCore::new(owned, policy_shared)))
    }

    /// 只读区间解析：先按底层缓冲真实长度校验 `SliceHandle`，再返回只读切片。
    ///
    /// backing 长度由底层对象 `AsRef<[u8]>::len()` 的真实长度提供，本接口不接收调用方传入的
    /// `backing_len` 参数，从签名层面杜绝调用方谎报长度绕过边界校验。
    pub fn resolve_slice(&self, h: SliceHandle) -> Result<&[u8], SliceError>
    where
        T: AsRef<[u8]>,
    {
        resolve_on(owned_ref(&self.0.owned), h)
    }
}

impl<T> Clone for SharedPooled<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Deref for SharedPooled<T> {
    type Target = T;

    fn deref(&self) -> &T {
        owned_ref(&self.0.owned)
    }
}
