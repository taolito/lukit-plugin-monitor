use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{
    Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, Process, ProcessRefreshKind,
    ProcessesToUpdate, RefreshKind, System,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct SampleOptions {
    pub collect_processes: bool,
    pub collect_process_disk_io: bool,
    pub collect_cpu_cores: bool,
    pub collect_history: bool,
    pub collect_brand: bool,
    pub collect_disk_io: bool,
    pub collect_disk_usage: bool,
    pub collect_temp: bool,
    pub collect_gpu: bool,
    pub collect_interfaces: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetInterfaceSnapshot {
    pub name: String,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub total_rx: u64,
    pub total_tx: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessMetric {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub ts_ms: u64,
    pub cpu: f32,
    pub mem: f32,
    pub rx_bps: u64,
    pub tx_bps: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSnapshot {
    pub timestamp_ms: u64,
    pub cpu_usage: f32,
    pub cpu_cores: Vec<f32>,
    pub cpu_brand: String,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub mem_usage: f32,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub active_interface: String,
    pub interfaces: Vec<NetInterfaceSnapshot>,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub cpu_temp_c: Option<f32>,
    pub gpu_usage: Option<f32>,
    pub top_processes: Vec<ProcessMetric>,
    pub latest_point: HistoryPoint,
    pub history: Vec<HistoryPoint>,
    pub uptime_secs: u64,
}

struct NetDeltaRow {
    snap: NetInterfaceSnapshot,
    rx_d: u64,
    tx_d: u64,
    is_virt: bool,
}

pub struct MetricsCollector {
    system: System,
    networks: Networks,
    disks: Option<Disks>,
    components: Option<Components>,
    last_tick: Instant,
    prev_net: HashMap<String, (u64, u64)>,
    iface_flags: HashMap<String, (bool, bool)>,
    history: VecDeque<HistoryPoint>,
    cpu_brand: String,
    core_count: f32,
    tick_counter: u64,
    default_route_iface: Option<String>,
    route_checked: bool,
    sticky_auto_iface: Option<String>,
    challenger_iface: Option<String>,
    challenger_streak: u8,
    gpu_sampler: Option<GpuSampler>,
    disk_io_sampler: Option<DiskIoSampler>,
    last_gpu_usage: Option<f32>,
    last_disk_used: u64,
    last_disk_total: u64,
    last_cpu_temp_c: Option<f32>,
    last_disk_sample_at: Instant,
    last_temp_sample_at: Instant,
    last_gpu_sample_at: Instant,
    last_route_check_at: Instant,
    prev_collect_disk_usage: bool,
    prev_collect_temp: bool,
    prev_collect_gpu: bool,
}

impl MetricsCollector {
    pub fn new() -> Self {
        let mut system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::nothing().with_ram()),
        );
        system.refresh_cpu_all();
        system.refresh_memory();

        let core_count = system.cpus().len().max(1) as f32;
        let cpu_brand = system
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "System CPU".to_string());

        let networks = Networks::new_with_refreshed_list();
        let mut prev_net = HashMap::with_capacity(networks.len());
        let mut iface_flags = HashMap::with_capacity(networks.len());
        for (name, data) in &networks {
            prev_net.insert(
                name.clone(),
                (data.total_received(), data.total_transmitted()),
            );
            iface_flags.insert(name.clone(), classify_interface(name));
        }

        // 磁盘、温度传感器、默认路由与 PDH 查询全部按需懒初始化，减少冷启动开销与常驻内存
        let init_now = Instant::now();
        Self {
            system,
            networks,
            disks: None,
            components: None,
            last_tick: init_now,
            prev_net,
            iface_flags,
            history: VecDeque::with_capacity(64),
            cpu_brand,
            core_count,
            tick_counter: 1,
            default_route_iface: None,
            route_checked: false,
            sticky_auto_iface: None,
            challenger_iface: None,
            challenger_streak: 0,
            gpu_sampler: None,
            disk_io_sampler: None,
            last_gpu_usage: None,
            last_disk_used: 0,
            last_disk_total: 0,
            last_cpu_temp_c: None,
            last_disk_sample_at: init_now,
            last_temp_sample_at: init_now,
            last_gpu_sample_at: init_now,
            last_route_check_at: init_now,
            prev_collect_disk_usage: false,
            prev_collect_temp: false,
            prev_collect_gpu: false,
        }
    }

    /// 系统从休眠唤醒时调用，重置差分与选卡基线，防止出现假峰值或沿用旧路由
    pub fn reset_baselines(&mut self) {
        self.networks.refresh(true);
        self.prev_net.clear();
        for (name, data) in &self.networks {
            self.prev_net.insert(
                name.clone(),
                (data.total_received(), data.total_transmitted()),
            );
        }
        self.route_checked = false;
        self.sticky_auto_iface = None;
        self.challenger_iface = None;
        self.challenger_streak = 0;
        self.last_tick = Instant::now();
    }

    /// 采样一次指标，并返回 `(MetricsSnapshot, rx_delta_bytes, tx_delta_bytes)`
    pub fn sample(
        &mut self,
        selected_interface: &str,
        opts: SampleOptions,
    ) -> (MetricsSnapshot, u64, u64) {
        let now = Instant::now();
        let raw_dt = now.duration_since(self.last_tick).as_secs_f64();
        let slept_long = raw_dt > 120.0;
        let dt = raw_dt.max(0.2);
        self.last_tick = now;
        self.tick_counter = self.tick_counter.wrapping_add(1);

        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.networks.refresh(true);

        // 系统级磁盘 IO 始终优先走 PDH，避免悬停/打开主面板时数据源在 PDH 与进程 IoCounters 间跳变
        let disk_io_pdh = if opts.collect_disk_io {
            let sampler = self.disk_io_sampler.get_or_insert_with(DiskIoSampler::new);
            sampler.sample()
        } else {
            None
        };

        let need_proc_disk_io =
            opts.collect_disk_io && (opts.collect_process_disk_io || disk_io_pdh.is_none());
        let need_proc_scan = opts.collect_processes || need_proc_disk_io;
        if need_proc_scan {
            let mut proc_kind = ProcessRefreshKind::nothing();
            if opts.collect_processes {
                proc_kind = proc_kind.with_cpu().with_memory();
            }
            if need_proc_disk_io {
                proc_kind = proc_kind.with_disk_usage();
            }
            self.system
                .refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind);
        }

        if opts.collect_disk_usage
            && (!self.prev_collect_disk_usage
                || now.duration_since(self.last_disk_sample_at) >= Duration::from_secs(5))
        {
            let mut created = false;
            let disks = self.disks.get_or_insert_with(|| {
                created = true;
                Disks::new_with_refreshed_list()
            });
            if !created {
                disks.refresh(true);
            }
            let (used, total) = compute_disk_totals(disks);
            self.last_disk_used = used;
            self.last_disk_total = total;
            self.last_disk_sample_at = now;
        }
        if opts.collect_temp
            && (!self.prev_collect_temp
                || now.duration_since(self.last_temp_sample_at) >= Duration::from_secs(5))
        {
            let mut created = false;
            let components = self.components.get_or_insert_with(|| {
                created = true;
                Components::new_with_refreshed_list()
            });
            if !created {
                components.refresh(true);
            }
            self.last_cpu_temp_c = extract_cpu_temp(components);
            self.last_temp_sample_at = now;
        }
        if opts.collect_gpu
            && (!self.prev_collect_gpu
                || now.duration_since(self.last_gpu_sample_at) >= Duration::from_secs(2))
        {
            let sampler = self.gpu_sampler.get_or_insert_with(GpuSampler::new);
            self.last_gpu_usage = sampler.sample();
            self.last_gpu_sample_at = now;
        }
        self.prev_collect_disk_usage = opts.collect_disk_usage;
        self.prev_collect_temp = opts.collect_temp;
        self.prev_collect_gpu = opts.collect_gpu;

        let cpu_usage = self.system.global_cpu_usage().clamp(0.0, 100.0);
        let cpu_cores: Vec<f32> = if opts.collect_cpu_cores {
            self.system
                .cpus()
                .iter()
                .map(|c| c.cpu_usage().clamp(0.0, 100.0))
                .collect()
        } else {
            Vec::new()
        };

        let mem_total = self.system.total_memory();
        let mem_used = self.system.used_memory();
        let mem_usage = if mem_total > 0 {
            ((mem_used as f64 / mem_total as f64) * 100.0) as f32
        } else {
            0.0
        };

        let use_all = selected_interface.is_empty() || selected_interface == "all";
        let use_auto = selected_interface == "auto";

        if use_auto
            && (!self.route_checked
                || now.duration_since(self.last_route_check_at) >= Duration::from_secs(10))
        {
            self.default_route_iface = detect_default_route_interface();
            self.route_checked = true;
            self.last_route_check_at = now;
        }

        let need_rows = opts.collect_interfaces || use_auto;
        let mut rows: Vec<NetDeltaRow> = if need_rows {
            Vec::with_capacity(self.networks.len())
        } else {
            Vec::new()
        };
        let mut phys_rx_total = 0u64;
        let mut phys_tx_total = 0u64;
        let mut all_rx_total = 0u64;
        let mut all_tx_total = 0u64;
        let mut has_physical = false;
        let mut selected_rx_delta = 0u64;
        let mut selected_tx_delta = 0u64;

        for (name, data) in &self.networks {
            let cur_rx = data.total_received();
            let cur_tx = data.total_transmitted();
            let (prev_rx, prev_tx) = if let Some(prev) = self.prev_net.get_mut(name) {
                let old = *prev;
                *prev = (cur_rx, cur_tx);
                old
            } else {
                self.prev_net.insert(name.clone(), (cur_rx, cur_tx));
                (cur_rx, cur_tx)
            };

            let (is_loopback, is_virt) = if let Some(&flags) = self.iface_flags.get(name) {
                flags
            } else {
                let flags = classify_interface(name);
                self.iface_flags.insert(name.clone(), flags);
                flags
            };
            if is_loopback {
                continue;
            }

            let rx_d = if slept_long { 0 } else { cur_rx.saturating_sub(prev_rx) };
            let tx_d = if slept_long { 0 } else { cur_tx.saturating_sub(prev_tx) };
            let rx_bps = ((rx_d as f64) / dt).round() as u64;
            let tx_bps = ((tx_d as f64) / dt).round() as u64;

            all_rx_total = all_rx_total.saturating_add(rx_d);
            all_tx_total = all_tx_total.saturating_add(tx_d);
            if !is_virt {
                has_physical = true;
                phys_rx_total = phys_rx_total.saturating_add(rx_d);
                phys_tx_total = phys_tx_total.saturating_add(tx_d);
            }

            if !use_all && !use_auto && name == selected_interface {
                selected_rx_delta = rx_d;
                selected_tx_delta = tx_d;
            }

            if need_rows {
                rows.push(NetDeltaRow {
                    snap: NetInterfaceSnapshot {
                        name: name.clone(),
                        rx_bps,
                        tx_bps,
                        total_rx: cur_rx,
                        total_tx: cur_tx,
                    },
                    rx_d,
                    tx_d,
                    is_virt,
                });
            }
        }

        // 定期清理已移除的虚拟/USB/VPN 网卡基线与分类缓存，防止只增不减
        if self.tick_counter % 30 == 0 {
            let networks_ref = &self.networks;
            if self.prev_net.len() > self.networks.len() {
                self.prev_net.retain(|k, _| networks_ref.get(k).is_some());
            }
            if self.iface_flags.len() > self.networks.len() {
                self.iface_flags.retain(|k, _| networks_ref.get(k).is_some());
            }
        }

        // 物理网卡优先排序，同类中按实时速率降序（复用预计算的 is_virt，零重复 lowercase 分配）
        rows.sort_by(|a, b| {
            a.is_virt
                .cmp(&b.is_virt)
                .then_with(|| {
                    (b.snap.rx_bps.saturating_add(b.snap.tx_bps))
                        .cmp(&(a.snap.rx_bps.saturating_add(a.snap.tx_bps)))
                })
        });

        let (eff_rx_d, eff_tx_d, resolved_active_iface) = if use_all {
            if has_physical {
                (phys_rx_total, phys_tx_total, "all".to_string())
            } else {
                (all_rx_total, all_tx_total, "all".to_string())
            }
        } else if use_auto {
            if let Some(idx) = self.resolve_auto_interface(&rows, dt) {
                let r = &rows[idx];
                (r.rx_d, r.tx_d, r.snap.name.clone())
            } else {
                (0, 0, "auto".to_string())
            }
        } else {
            (
                selected_rx_delta,
                selected_tx_delta,
                selected_interface.to_string(),
            )
        };
        let net_rx_bps = ((eff_rx_d as f64) / dt).round() as u64;
        let net_tx_bps = ((eff_tx_d as f64) / dt).round() as u64;

        let interfaces: Vec<NetInterfaceSnapshot> = if opts.collect_interfaces {
            rows.into_iter().map(|r| r.snap).collect()
        } else {
            Vec::new()
        };

        // 按需采集进程排行与全系统磁盘 IO；维护固定容量 Top-15 有序列表，避免全量进程临时 Vec 分配
        let (mut disk_read_total, mut disk_write_total) = disk_io_pdh.unwrap_or((0, 0));
        let sum_proc_disk_io = disk_io_pdh.is_none() && opts.collect_disk_io;
        let top_processes = if opts.collect_processes {
            const TOP_N: usize = 15;
            let proc_map = self.system.processes();
            let mut top: Vec<(f32, u64, u64, u64, u32, &Process)> = Vec::with_capacity(TOP_N);
            let cmp = |a: &(f32, u64, u64, u64, u32, &Process),
                       b: &(f32, u64, u64, u64, u32, &Process)| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.1.cmp(&a.1))
            };
            for p in proc_map.values() {
                let (r_bps, w_bps) = if need_proc_disk_io {
                    let du = p.disk_usage();
                    let r = ((du.read_bytes as f64) / dt).round() as u64;
                    let w = ((du.written_bytes as f64) / dt).round() as u64;
                    if sum_proc_disk_io {
                        disk_read_total = disk_read_total.saturating_add(r);
                        disk_write_total = disk_write_total.saturating_add(w);
                    }
                    (r, w)
                } else {
                    (0, 0)
                };
                let cpu_pct = (p.cpu_usage() / self.core_count).clamp(0.0, 100.0);
                let mem = p.memory();
                let entry = (cpu_pct, mem, r_bps, w_bps, p.pid().as_u32(), p);
                if top.len() == TOP_N {
                    if let Some(last) = top.last() {
                        if cmp(&entry, last) != std::cmp::Ordering::Less {
                            continue;
                        }
                    }
                    top.pop();
                }
                let pos = top
                    .iter()
                    .position(|existing| cmp(&entry, existing) == std::cmp::Ordering::Less)
                    .unwrap_or(top.len());
                top.insert(pos, entry);
            }
            top.into_iter()
                .map(|(cpu_percent, memory_bytes, disk_read_bps, disk_write_bps, pid, p)| {
                    ProcessMetric {
                        pid,
                        name: p.name().to_string_lossy().into_owned(),
                        cpu_percent,
                        memory_bytes,
                        disk_read_bps,
                        disk_write_bps,
                    }
                })
                .collect()
        } else if sum_proc_disk_io {
            for p in self.system.processes().values() {
                let du = p.disk_usage();
                disk_read_total =
                    disk_read_total.saturating_add(((du.read_bytes as f64) / dt).round() as u64);
                disk_write_total =
                    disk_write_total.saturating_add(((du.written_bytes as f64) / dt).round() as u64);
            }
            Vec::new()
        } else {
            Vec::new()
        };

        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let latest_point = HistoryPoint {
            ts_ms,
            cpu: cpu_usage,
            mem: mem_usage,
            rx_bps: net_rx_bps,
            tx_bps: net_tx_bps,
        };
        self.history.push_back(latest_point);
        while self.history.len() > 60 {
            self.history.pop_front();
        }

        let snap = MetricsSnapshot {
            timestamp_ms: ts_ms,
            cpu_usage,
            cpu_cores,
            cpu_brand: if opts.collect_brand {
                self.cpu_brand.clone()
            } else {
                String::new()
            },
            mem_used_bytes: mem_used,
            mem_total_bytes: mem_total,
            mem_usage,
            net_rx_bps,
            net_tx_bps,
            active_interface: resolved_active_iface,
            interfaces,
            disk_read_bps: disk_read_total,
            disk_write_bps: disk_write_total,
            disk_used_bytes: self.last_disk_used,
            disk_total_bytes: self.last_disk_total,
            cpu_temp_c: self.last_cpu_temp_c,
            gpu_usage: self.last_gpu_usage,
            top_processes,
            latest_point,
            history: if opts.collect_history {
                self.history.iter().copied().collect()
            } else {
                Vec::new()
            },
            uptime_secs: System::uptime(),
        };

        (snap, eff_rx_d, eff_tx_d)
    }

    /// 业内最佳实践自动选卡：
    /// 1) 优先锁定系统默认路由的物理网卡（过滤 TUN/WSL/Hyper-V/VMware/Docker 等虚拟适配器）；
    /// 2) 若默认路由被代理 TUN 接管，则自动回落至最活跃的真实物理网卡，避免虚高与乱跳；
    /// 3) 防抖粘滞（Hysteresis）：仅当另一张物理网卡连续 3 个采样周期流量显著高于当前网卡（>2x 且 >64 KB/s）才切换；
    /// 4) 空载时保持当前锁定网卡不漂移。
    fn resolve_auto_interface(&mut self, rows: &[NetDeltaRow], dt: f64) -> Option<usize> {
        if rows.is_empty() {
            return None;
        }

        let mut sticky_idx = self
            .sticky_auto_iface
            .as_deref()
            .and_then(|s| rows.iter().position(|r| r.snap.name == s));
        if sticky_idx.is_none() && self.sticky_auto_iface.is_some() {
            self.sticky_auto_iface = None;
            self.challenger_iface = None;
            self.challenger_streak = 0;
        }

        if sticky_idx.is_none() {
            if let Some(ref def_name) = self.default_route_iface {
                if let Some(idx) = rows
                    .iter()
                    .position(|r| &r.snap.name == def_name && !r.is_virt)
                {
                    sticky_idx = Some(idx);
                    self.sticky_auto_iface = Some(def_name.clone());
                }
            }
        }

        if sticky_idx.is_none() {
            let mut best_phys: Option<(usize, u64, u64)> = None;
            let mut best_any: Option<(usize, u64, u64)> = None;
            let mut def_any: Option<usize> = None;
            let def_ref = self.default_route_iface.as_deref();
            for (idx, r) in rows.iter().enumerate() {
                let key_d = r.rx_d.saturating_add(r.tx_d);
                let key_t = r.snap.total_rx.saturating_add(r.snap.total_tx);
                if def_ref == Some(r.snap.name.as_str()) {
                    def_any = Some(idx);
                }
                if !r.is_virt
                    && best_phys
                        .map(|(_, bd, bt)| (key_d, key_t) > (bd, bt))
                        .unwrap_or(true)
                {
                    best_phys = Some((idx, key_d, key_t));
                }
                if best_any
                    .map(|(_, bd, bt)| (key_d, key_t) > (bd, bt))
                    .unwrap_or(true)
                {
                    best_any = Some((idx, key_d, key_t));
                }
            }
            let chosen = best_phys
                .map(|(i, _, _)| i)
                .or(def_any)
                .or_else(|| best_any.map(|(i, _, _)| i));
            sticky_idx = chosen;
            self.sticky_auto_iface = chosen.map(|i| rows[i].snap.name.clone());
        }

        let cur_idx = sticky_idx?;
        let current_row = &rows[cur_idx];
        let cur_bps = ((current_row.rx_d.saturating_add(current_row.tx_d) as f64) / dt) as u64;
        let cur_virt = current_row.is_virt;
        let cur_name = &current_row.snap.name;

        let best_phys_candidate = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.is_virt && &r.snap.name != cur_name)
            .max_by_key(|(_, r)| r.rx_d.saturating_add(r.tx_d))
            .map(|(i, r)| {
                (
                    i,
                    r.snap.name.as_str(),
                    ((r.rx_d.saturating_add(r.tx_d) as f64) / dt) as u64,
                )
            });

        let mut final_idx = cur_idx;
        if let Some((cand_idx, cand_name, cand_bps)) = best_phys_candidate {
            if cur_virt && cand_bps > 1024 {
                self.sticky_auto_iface = Some(cand_name.to_string());
                self.challenger_iface = None;
                self.challenger_streak = 0;
                final_idx = cand_idx;
            } else if cand_bps > 65_536 && cand_bps > cur_bps.saturating_mul(2) {
                if self.challenger_iface.as_deref() == Some(cand_name) {
                    self.challenger_streak = self.challenger_streak.saturating_add(1);
                } else {
                    self.challenger_iface = Some(cand_name.to_string());
                    self.challenger_streak = 1;
                }
                if self.challenger_streak >= 3 {
                    self.sticky_auto_iface = Some(cand_name.to_string());
                    self.challenger_iface = None;
                    self.challenger_streak = 0;
                    final_idx = cand_idx;
                }
            } else {
                self.challenger_iface = None;
                self.challenger_streak = 0;
            }
        } else {
            self.challenger_iface = None;
            self.challenger_streak = 0;
        }

        Some(final_idx)
    }
}

fn compute_disk_totals(disks: &Disks) -> (u64, u64) {
    let mut disk_total = 0u64;
    let mut disk_used = 0u64;
    for d in disks {
        let total = d.total_space();
        disk_total = disk_total.saturating_add(total);
        disk_used = disk_used.saturating_add(total.saturating_sub(d.available_space()));
    }
    (disk_used, disk_total)
}

fn extract_cpu_temp(components: &Components) -> Option<f32> {
    let mut fallback_temp: Option<f32> = None;
    for c in components {
        if let Some(temp) = c.temperature() {
            if temp.is_finite() && temp > 1.0 && temp < 150.0 {
                if fallback_temp.is_none() {
                    fallback_temp = Some(temp);
                }
                let lower = c.label().to_ascii_lowercase();
                if lower.contains("cpu")
                    || lower.contains("package")
                    || lower.contains("core")
                    || lower.contains("tctl")
                    || lower.contains("soc")
                {
                    return Some(temp);
                }
            }
        }
    }
    fallback_temp
}

fn is_loopback_lower(lower: &str) -> bool {
    lower == "lo" || lower.starts_with("lo0") || lower.contains("loopback")
}

fn is_virtual_lower(lower: &str) -> bool {
    const PATTERNS: &[&str] = &[
        "vethernet",
        "wsl",
        "hyper-v",
        "vmware",
        "vmnet",
        "virtualbox",
        "vbox",
        "teredo",
        "isatap",
        "6to4",
        "wintun",
        "wireguard",
        "tailscale",
        "zerotier",
        "clash",
        "mihomo",
        "sing-box",
        "shadowsocks",
        "v2ray",
        "openvpn",
        "tap-windows",
        "nordlynx",
        "utun",
        "docker",
        "veth",
        "virbr",
        "podman",
        "flannel",
        "kube",
        "npcap",
        "bluetooth",
        "本地连接*",
        "local area connection*",
    ];
    if PATTERNS.iter().any(|p| lower.contains(p)) {
        return true;
    }
    lower == "meta"
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("wg")
        || lower.starts_with("br-")
        || lower.starts_with("zt")
}

/// 单次小写化同时判定回环与虚拟网卡
fn classify_interface(name: &str) -> (bool, bool) {
    let lower = name.to_ascii_lowercase();
    let loopback = is_loopback_lower(&lower);
    let virt = !loopback && is_virtual_lower(&lower);
    (loopback, virt)
}

#[cfg(test)]
pub fn is_loopback_interface(name: &str) -> bool {
    is_loopback_lower(&name.to_ascii_lowercase())
}

#[cfg(test)]
pub fn is_virtual_interface(name: &str) -> bool {
    is_virtual_lower(&name.to_ascii_lowercase())
}

#[cfg(windows)]
fn detect_default_route_interface() -> Option<String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToAlias, GetBestInterface,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;

    unsafe {
        let mut if_index: u32 = 0;
        let dest_ip = u32::from_ne_bytes([8, 8, 8, 8]);
        if GetBestInterface(dest_ip, &mut if_index) != 0 || if_index == 0 {
            return None;
        }
        let mut luid: NET_LUID_LH = std::mem::zeroed();
        if ConvertInterfaceIndexToLuid(if_index, &mut luid) != 0 {
            return None;
        }
        let mut alias_buf = [0u16; 257];
        if ConvertInterfaceLuidToAlias(&luid, alias_buf.as_mut_ptr(), alias_buf.len()) != 0 {
            return None;
        }
        let len = alias_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(alias_buf.len());
        let name = String::from_utf16_lossy(&alias_buf[..len])
            .trim()
            .to_string();
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }
}

#[cfg(target_os = "linux")]
fn detect_default_route_interface() -> Option<String> {
    let content = std::fs::read_to_string("/proc/net/route").ok()?;
    let mut best: Option<(u32, String)> = None;
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 7 && cols[1] == "00000000" {
            let metric = cols[6].parse::<u32>().unwrap_or(u32::MAX);
            let iface = cols[0].to_string();
            if best.as_ref().map(|(m, _)| metric < *m).unwrap_or(true) {
                best = Some((metric, iface));
            }
        }
    }
    best.map(|(_, iface)| iface)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn detect_default_route_interface() -> Option<String> {
    None
}

struct DiskIoSampler {
    #[cfg(windows)]
    query: isize,
    #[cfg(windows)]
    read_counter: isize,
    #[cfg(windows)]
    write_counter: isize,
    #[cfg(windows)]
    primed: bool,
}

impl DiskIoSampler {
    fn new() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Performance::{
                PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW,
            };
            let mut query: isize = 0;
            let mut read_counter: isize = 0;
            let mut write_counter: isize = 0;
            let mut primed = false;
            unsafe {
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) == 0 && query != 0 {
                    let read_path: Vec<u16> = "\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    let write_path: Vec<u16> = "\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    if PdhAddEnglishCounterW(query, read_path.as_ptr(), 0, &mut read_counter) == 0
                        && PdhAddEnglishCounterW(query, write_path.as_ptr(), 0, &mut write_counter)
                            == 0
                        && read_counter != 0
                        && write_counter != 0
                    {
                        let _ = PdhCollectQueryData(query);
                        primed = true;
                    } else {
                        let _ = PdhCloseQuery(query);
                        query = 0;
                        read_counter = 0;
                        write_counter = 0;
                    }
                }
            }
            return Self {
                query,
                read_counter,
                write_counter,
                primed,
            };
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    fn sample(&mut self) -> Option<(u64, u64)> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Performance::{
                PdhCollectQueryData, PdhGetFormattedCounterValue, PDH_FMT_COUNTERVALUE,
                PDH_FMT_DOUBLE,
            };
            if self.query == 0 || !self.primed {
                return None;
            }
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return None;
                }
                let mut r_val: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
                let mut w_val: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
                if PdhGetFormattedCounterValue(
                    self.read_counter,
                    PDH_FMT_DOUBLE,
                    std::ptr::null_mut(),
                    &mut r_val,
                ) != 0
                    || PdhGetFormattedCounterValue(
                        self.write_counter,
                        PDH_FMT_DOUBLE,
                        std::ptr::null_mut(),
                        &mut w_val,
                    ) != 0
                {
                    return None;
                }
                if r_val.CStatus != 0 || w_val.CStatus != 0 {
                    return None;
                }
                let r = if r_val.Anonymous.doubleValue.is_finite() {
                    r_val.Anonymous.doubleValue.max(0.0).round() as u64
                } else {
                    0
                };
                let w = if w_val.Anonymous.doubleValue.is_finite() {
                    w_val.Anonymous.doubleValue.max(0.0).round() as u64
                } else {
                    0
                };
                Some((r, w))
            }
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

#[cfg(windows)]
impl Drop for DiskIoSampler {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                let _ = windows_sys::Win32::System::Performance::PdhCloseQuery(self.query);
            }
        }
    }
}

struct GpuSampler {
    #[cfg(windows)]
    query: isize,
    #[cfg(windows)]
    counter: isize,
    #[cfg(windows)]
    primed: bool,
    #[cfg(windows)]
    buf: Vec<windows_sys::Win32::System::Performance::PDH_FMT_COUNTERVALUE_ITEM_W>,
    #[cfg(windows)]
    per_gpu: Vec<(u64, f64)>,
}

#[cfg(windows)]
fn parse_hex_u32_utf16(slice: &[u16]) -> Option<u32> {
    if slice.is_empty() || slice.len() > 8 {
        return None;
    }
    let mut val = 0u32;
    for &c in slice {
        let digit = if (b'0' as u16..=b'9' as u16).contains(&c) {
            (c - b'0' as u16) as u32
        } else if (b'a' as u16..=b'f' as u16).contains(&c) {
            (c - b'a' as u16 + 10) as u32
        } else if (b'A' as u16..=b'F' as u16).contains(&c) {
            (c - b'A' as u16 + 10) as u32
        } else {
            return None;
        };
        val = (val << 4) | digit;
    }
    Some(val)
}

#[cfg(windows)]
fn extract_gpu_luid_key(name_ptr: *const u16) -> Option<u64> {
    if name_ptr.is_null() {
        return None;
    }
    // 零堆分配扫描 UTF-16: "pid_1234_luid_0x00000000_0x00012345_phys_0_eng_0_engtype_3D"
    const NEEDLE: [u16; 7] = [
        b'l' as u16,
        b'u' as u16,
        b'i' as u16,
        b'd' as u16,
        b'_' as u16,
        b'0' as u16,
        b'x' as u16,
    ];
    let mut len = 0usize;
    unsafe {
        while len < 260 && *name_ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(name_ptr, len);
        let pos = slice.windows(NEEDLE.len()).position(|w| w == NEEDLE)?;
        let rest = &slice[pos + NEEDLE.len()..];
        let sep = rest.iter().position(|&c| c == b'_' as u16)?;
        let hi = parse_hex_u32_utf16(&rest[..sep])? as u64;
        let after_hi = &rest[sep + 1..];
        if after_hi.len() < 3 || after_hi[0] != b'0' as u16 || after_hi[1] != b'x' as u16 {
            return None;
        }
        let lo_part = &after_hi[2..];
        let lo_end = lo_part.iter().position(|&c| c == b'_' as u16).unwrap_or(lo_part.len());
        let lo = parse_hex_u32_utf16(&lo_part[..lo_end])? as u64;
        Some((hi << 32) | lo)
    }
}

impl GpuSampler {
    fn new() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Performance::{
                PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW,
            };
            let mut query: isize = 0;
            let mut counter: isize = 0;
            let mut primed = false;
            unsafe {
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) == 0 && query != 0 {
                    let path: Vec<u16> = "\\GPU Engine(*engtype_3D)\\Utilization Percentage"
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) == 0
                        && counter != 0
                    {
                        let _ = PdhCollectQueryData(query);
                        primed = true;
                    } else {
                        let _ = PdhCloseQuery(query);
                        query = 0;
                    }
                }
            }
            return Self {
                query,
                counter,
                primed,
                buf: Vec::new(),
                per_gpu: Vec::new(),
            };
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    fn sample(&mut self) -> Option<f32> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Performance::{
                PdhCollectQueryData, PdhGetFormattedCounterArrayW, PDH_FMT_COUNTERVALUE_ITEM_W,
                PDH_FMT_DOUBLE,
            };
            if self.query == 0 || self.counter == 0 || !self.primed {
                return None;
            }
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return None;
                }
                const PDH_MORE_DATA: u32 = 0x8000_07D2;
                let elem_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                let mut item_count: u32 = 0;
                let mut buf_size: u32 = (self.buf.len() * elem_size) as u32;
                let mut status = if buf_size > 0 {
                    PdhGetFormattedCounterArrayW(
                        self.counter,
                        PDH_FMT_DOUBLE,
                        &mut buf_size,
                        &mut item_count,
                        self.buf.as_mut_ptr(),
                    )
                } else {
                    PDH_MORE_DATA
                };
                if status == PDH_MORE_DATA {
                    if buf_size == 0 {
                        let _ = PdhGetFormattedCounterArrayW(
                            self.counter,
                            PDH_FMT_DOUBLE,
                            &mut buf_size,
                            &mut item_count,
                            std::ptr::null_mut(),
                        );
                    }
                    if buf_size == 0 {
                        return Some(0.0);
                    }
                    let needed = (((buf_size as usize) + elem_size - 1) / elem_size).max(1);
                    if self.buf.len() < needed {
                        self.buf.resize(needed, std::mem::zeroed());
                    }
                    buf_size = (self.buf.len() * elem_size) as u32;
                    status = PdhGetFormattedCounterArrayW(
                        self.counter,
                        PDH_FMT_DOUBLE,
                        &mut buf_size,
                        &mut item_count,
                        self.buf.as_mut_ptr(),
                    );
                }
                if status != 0 {
                    return None;
                }
                if item_count == 0 {
                    return Some(0.0);
                }
                self.per_gpu.clear();
                let mut fallback_sum = 0.0f64;
                let mut any_valid = false;
                for item in self.buf.iter().take(item_count as usize) {
                    if item.FmtValue.CStatus == 0 {
                        let v = item.FmtValue.Anonymous.doubleValue;
                        if v.is_finite() {
                            any_valid = true;
                            if v > 0.0 {
                                if let Some(luid) = extract_gpu_luid_key(item.szName) {
                                    if let Some(entry) =
                                        self.per_gpu.iter_mut().find(|(k, _)| *k == luid)
                                    {
                                        entry.1 += v;
                                    } else {
                                        self.per_gpu.push((luid, v));
                                    }
                                } else {
                                    fallback_sum += v;
                                }
                            }
                        }
                    }
                }
                if !any_valid {
                    return None;
                }
                let peak = if !self.per_gpu.is_empty() {
                    self.per_gpu.iter().map(|(_, v)| *v).fold(0.0f64, f64::max)
                } else {
                    fallback_sum
                };
                return Some((peak as f32).clamp(0.0, 100.0));
            }
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
                for entry in entries.flatten() {
                    let p = entry.path().join("device/gpu_busy_percent");
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        if let Ok(val) = text.trim().parse::<f32>() {
                            return Some(val.clamp(0.0, 100.0));
                        }
                    }
                }
            }
            None
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            None
        }
    }
}

#[cfg(windows)]
impl Drop for GpuSampler {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                let _ = windows_sys::Win32::System::Performance::PdhCloseQuery(self.query);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, rx_d: u64, tx_d: u64, total: u64, is_virt: bool) -> NetDeltaRow {
        NetDeltaRow {
            snap: NetInterfaceSnapshot {
                name: name.to_string(),
                rx_bps: rx_d,
                tx_bps: tx_d,
                total_rx: total,
                total_tx: 0,
            },
            rx_d,
            tx_d,
            is_virt,
        }
    }

    #[test]
    fn filters_virtual_and_loopback_interfaces() {
        assert!(is_loopback_interface("lo"));
        assert!(is_loopback_interface("Loopback Pseudo-Interface 1"));
        assert!(is_virtual_interface("vEthernet (WSL)"));
        assert!(is_virtual_interface("Clash"));
        assert!(is_virtual_interface("VMware Network Adapter VMnet8"));
        assert!(is_virtual_interface("docker0"));
        assert!(is_virtual_interface("tun0"));
        assert!(!is_virtual_interface("WLAN"));
        assert!(!is_virtual_interface("以太网"));
        assert!(!is_virtual_interface("Ethernet"));
        assert!(!is_virtual_interface("enp3s0"));
    }

    #[test]
    fn auto_selection_prefers_physical_and_uses_hysteresis() {
        let mut collector = MetricsCollector::new();
        collector.default_route_iface = Some("WLAN".to_string());
        collector.sticky_auto_iface = None;

        let initial_rows = vec![
            row("WLAN", 50_000, 10_000, 1_000_000, false),
            row("Clash", 500_000, 100_000, 2_000_000, true),
            row("以太网", 0, 0, 500_000, false),
        ];
        assert_eq!(
            collector
                .resolve_auto_interface(&initial_rows, 1.0)
                .map(|i| initial_rows[i].snap.name.as_str()),
            Some("WLAN")
        );

        let high_eth_rows = vec![
            row("WLAN", 50_000, 10_000, 1_000_000, false),
            row("Clash", 500_000, 100_000, 2_000_000, true),
            row("以太网", 300_000, 50_000, 850_000, false),
        ];
        assert_eq!(
            collector
                .resolve_auto_interface(&high_eth_rows, 1.0)
                .map(|i| high_eth_rows[i].snap.name.as_str()),
            Some("WLAN")
        );
        assert_eq!(
            collector
                .resolve_auto_interface(&high_eth_rows, 1.0)
                .map(|i| high_eth_rows[i].snap.name.as_str()),
            Some("WLAN")
        );
        assert_eq!(
            collector
                .resolve_auto_interface(&high_eth_rows, 1.0)
                .map(|i| high_eth_rows[i].snap.name.as_str()),
            Some("以太网")
        );
    }
}
