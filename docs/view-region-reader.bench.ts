// G39-D4 TS 侧 reader 基准（issue#315 证据臂，仅 NEW 证据——Rust 侧配对见
// verify/2026-12-17-wave3/gh-315/，本文件不做 OLD↔NEW 配对）。
//
// 跑法：node docs/view-region-reader.bench.ts
// 输出 ns/entry 与 MB/s；字节构造与 `view-region-reader.test.ts` 的
// regionRaw/regionAuto 逐行同构（常量同一冻结模块，无第三方依赖）。
//
// 臂：
//   scan_n10000_d1     —— D=1 词表基线（对照 Rust view_region_scan/dense_10000）
//   scan_n10000_d4096  —— D=4096 词表 × 10k 条目全未声明（O(N×D) 目标场景；
//                          Rust 同形臂 declsd_n10000_d4096 当前 iter().any()
//                          实测 ≈1.8 µs/entry，TS Set 化后期望 O(N)）
//   lockfree_n10000_d1 —— SAB lock-free 入口（acquire→scan→acquire 全程）

import { performance } from "node:perf_hooks";

import {
  readRegionLockFree,
  readRegionSnapshot,
  sabBacking,
} from "./view-region-reader.ts";
import {
  ENTRY_LEN,
  HEADER_LEN,
  INDEX_OFFSET_V1,
  KIND_COUNT,
  OFFSET_BINDING_COUNT,
  OFFSET_INDEX_OFFSET,
  OFFSET_MAGIC,
  OFFSET_PROTOCOL,
  OFFSET_PUBLISH_SEQ,
  OFFSET_REGION_ID,
  PROTOCOL_VERSION,
  SEG_ALIGN,
  TLV_HEADER_LEN,
} from "./view-bridge-constants/view_bridge_constants.ts";

const MAGIC = [0x55, 0x56, 0x42, 0x52]; // "UVBR"
const TAG_U64 = 0;
const KIND = KIND_COUNT;

function tlvU64(value: bigint): Uint8Array {
  const out = new Uint8Array(TLV_HEADER_LEN + 8);
  out[0] = TAG_U64;
  new DataView(out.buffer).setUint32(1, 8, true);
  new DataView(out.buffer).setBigUint64(TLV_HEADER_LEN, value, true);
  return out;
}

/** regionAuto 同构（与 view-region-reader.test.ts 逐行同形）：段 8 字节对齐、
 * 紧随索引区；id 唯一（禁重复 ID）。 */
function regionAuto(
  sequence: number,
  segs: [id: number, kind: number, seg: Uint8Array][],
): Uint8Array {
  let cursor = HEADER_LEN + ENTRY_LEN * segs.length;
  const meta: [number, number, number, number][] = [];
  const chunks: Uint8Array[] = [];
  for (const [id, kind, seg] of segs) {
    const pad = (SEG_ALIGN - (cursor % SEG_ALIGN)) % SEG_ALIGN;
    if (pad > 0) {
      chunks.push(new Uint8Array(pad));
      cursor += pad;
    }
    meta.push([id, kind, cursor, seg.byteLength]);
    chunks.push(seg);
    cursor += seg.byteLength;
  }
  const bytes = new Uint8Array(cursor);
  const view = new DataView(bytes.buffer);
  bytes.set(MAGIC, OFFSET_MAGIC);
  view.setUint16(OFFSET_PROTOCOL, PROTOCOL_VERSION, true);
  view.setBigUint64(OFFSET_PUBLISH_SEQ, BigInt(sequence), true);
  view.setUint32(OFFSET_REGION_ID, 1, true);
  view.setUint32(OFFSET_BINDING_COUNT, segs.length, true);
  view.setBigUint64(OFFSET_INDEX_OFFSET, BigInt(INDEX_OFFSET_V1), true);
  meta.forEach(([id, kind, off, len], i) => {
    const e = new Uint8Array(ENTRY_LEN);
    const ev = new DataView(e.buffer);
    ev.setUint32(0, id, true);
    ev.setUint16(4, kind, true);
    ev.setBigUint64(8, BigInt(off), true);
    ev.setUint32(16, len, true);
    bytes.set(e, HEADER_LEN + ENTRY_LEN * i);
  });
  let at = HEADER_LEN + ENTRY_LEN * segs.length;
  for (const c of chunks) {
    bytes.set(c, at);
    at += c.byteLength;
  }
  return bytes;
}

/** n 条目全 kind 声明/未声明两形态的夹具。 */
function fixture(n: number, kindOf: (i: number) => number): Uint8Array {
  const segs: [number, number, Uint8Array][] = [];
  for (let i = 0; i < n; i++) {
    segs.push([i, kindOf(i), tlvU64(BigInt(i * 3))]);
  }
  return regionAuto(2, segs);
}

function median(xs: number[]): number {
  const s = [...xs].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

/** 预热 20 次 + 采 30 轮取中位（与 Rust 侧 warm 400ms/meas 1s 量级对齐）。 */
function measure(run: () => unknown, iters: number): number {
  for (let i = 0; i < 20; i++) run();
  const samples: number[] = [];
  for (let i = 0; i < 30; i++) {
    const t0 = performance.now();
    run();
    samples.push(performance.now() - t0);
  }
  return median(samples) / iters * 1e6; // ns/entry（iters = 条目数）
}

const N = 10_000;
const D = 4096;

// scan_n10000_d1：全部已声明。
{
  const bytes = fixture(N, () => KIND);
  const decls = [KIND];
  const ns = measure(() => readRegionSnapshot(bytes, decls), N);
  console.log(
    `scan_n10000_d1      ${(ns).toFixed(1)} ns/entry  (${(1000 / ns).toFixed(2)} Melem/s)`,
  );
}

// scan_n10000_d4096：条目 kind 4097..=8192 全部未声明（O(N×D) 目标场景形态）。
{
  const bytes = fixture(N, (i) => D + (i % D) + 1);
  const decls: number[] = [];
  for (let k = 1; k <= D; k++) decls.push(k);
  const ns = measure(() => readRegionSnapshot(bytes, decls), N);
  console.log(
    `scan_n10000_d4096   ${(ns).toFixed(1)} ns/entry  (${(1000 / ns).toFixed(2)} Melem/s)`,
  );
}

// lockfree_n10000_d1：SAB 背衬 lock-free 入口（even 快照直读成功形态）。
{
  const bytes = fixture(N, () => KIND);
  const sab = new SharedArrayBuffer(bytes.byteLength);
  new Uint8Array(sab).set(bytes);
  const backing = sabBacking(sab);
  const decls = [KIND];
  const ns = measure(() => readRegionLockFree(backing, decls), N);
  console.log(
    `lockfree_n10000_d1  ${(ns).toFixed(1)} ns/entry  (${(1000 / ns).toFixed(2)} Melem/s)`,
  );
}
