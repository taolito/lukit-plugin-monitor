use std::collections::{HashMap, VecDeque};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{
    Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, ProcessRefreshKind,
    ProcessesToUpdate, RefreshKind, System,
};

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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SensorMetric {
    pub label: String,
    pub temp_c: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub ts_ms: u64,
    pub cpu: f32,
    pub mem: f32,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub disk_bps: u64,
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
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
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
    pub sensors: Vec<SensorMetric>,
    pub top_processes: Vec<ProcessMetric>,
    pub history: Vec<HistoryPoint>,
    pub uptime_secs: u64,
}

pub struct MetricsCollector {
    system: System,
    networks: Networks,
    disks: Disks,
    components: Components,
    last_tick: Instant,
    prev_net: HashMap<String, (u64, u64)>,
    history: VecDeque<HistoryPoint>,
    cpu_brand: String,
    tick_counter: u64,
    default_route_iface: Option<String>,
    sticky_auto_iface: Option<String>,
    challenger_iface: Option<String>,
    challenger_streak: u8,
    gpu_sampler: GpuSampler,
    last_gpu_usage: Option<f32>,
}

impl MetricsCollector {
    pub fn new() -> Self {
        let mut system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        system.refresh_cpu_all();
        system.refresh_memory();

        let cpu_brand = system
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "System CPU".to_string());

        let networks = Networks::new_with_refreshed_list();
        let mut prev_net = HashMap::new();
        for (name, data) in &networks {
            prev_net.insert(name.clone(), (data.total_received(), data.total_transmitted()));
        }

        let disks = Disks::new_with_refreshed_list();
        let components = Components::new_with_refreshed_list();

        let default_route_iface = detect_default_route_interface();
        Self {
            system,
            networks,
            disks,
            components,
            last_tick: Instant::now(),
            prev_net,
            history: VecDeque::with_capacity(64),
            cpu_brand,
            tick_counter: 0,
            default_route_iface,
            sticky_auto_iface: None,
            challenger_iface: None,
            challenger_streak: 0,
            gpu_sampler: GpuSampler::new(),
            last_gpu_usage: None,
        }
    }

    /// 系统从休眠唤醒时调用，重置差分基线，防止出现假峰值
    pub fn reset_baselines(&mut self) {
        self.networks.refresh(true);
        self.prev_net.clear();
        for (name, data) in &self.networks {
            self.prev_net
                .insert(name.clone(), (data.total_received(), data.total_transmitted()));
        }
        self.last_tick = Instant::now();
    }

    /// 采样一次指标，并返回 `(MetricsSnapshot, rx_delta_bytes, tx_delta_bytes)`
    pub fn sample(&mut self, selected_interface: &str) -> (MetricsSnapshot, u64, u64) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().max(0.2);
        self.last_tick = now;
        self.tick_counter = self.tick_counter.wrapping_add(1);

        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage(),
        );
        self.networks.refresh(true);

        if self.tick_counter % 5 == 1 {
            self.disks.refresh(true);
            self.components.refresh(true);
        }
        if self.tick_counter == 1 || self.tick_counter % 2 == 0 {
            self.last_gpu_usage = self.gpu_sampler.sample();
        }

        let cpu_usage = self.system.global_cpu_usage().clamp(0.0, 100.0);
        let cpu_cores: Vec<f32> = self
            .system
            .cpus()
            .iter()
            .map(|c| c.cpu_usage().clamp(0.0, 100.0))
            .collect();

        let mem_total = self.system.total_memory();
        let mem_used = self.system.used_memory();
        let mem_usage = if mem_total > 0 {
            ((mem_used as f64 / mem_total as f64) * 100.0) as f32
        } else {
            0.0
        };
        let swap_total = self.system.total_swap();
        let swap_used = self.system.used_swap();

        if self.tick_counter == 1 || self.tick_counter % 10 == 0 {
            self.default_route_iface = detect_default_route_interface();
        }

        let mut interfaces = Vec::new();
        let mut phys_rx_total = 0u64;
        let mut phys_tx_total = 0u64;
        let mut all_rx_total = 0u64;
        let mut all_tx_total = 0u64;
        let mut has_physical = false;
        let mut selected_rx_delta = 0u64;
        let mut selected_tx_delta = 0u64;
        let use_all = selected_interface.is_empty() || selected_interface == "all";
        let use_auto = selected_interface == "auto";

        // 收集每张非回环网卡的 (rx_d, tx_d, total_sum, is_virtual)
        let mut net_deltas: HashMap<String, (u64, u64, u64, bool)> = HashMap::new();

        for (name, data) in &self.networks {
            let cur_rx = data.total_received();
            let cur_tx = data.total_transmitted();
            let (prev_rx, prev_tx) = self
                .prev_net
                .insert(name.clone(), (cur_rx, cur_tx))
                .unwrap_or((cur_rx, cur_tx));

            let rx_d = cur_rx.saturating_sub(prev_rx);
            let tx_d = cur_tx.saturating_sub(prev_tx);

            if is_loopback_interface(name) {
                continue;
            }

            let is_virt = is_virtual_interface(name);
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

            net_deltas.insert(
                name.clone(),
                (rx_d, tx_d, cur_rx.saturating_add(cur_tx), is_virt),
            );

            interfaces.push(NetInterfaceSnapshot {
                name: name.clone(),
                rx_bps,
                tx_bps,
                total_rx: cur_rx,
                total_tx: cur_tx,
            });
        }
        // 物理网卡优先排序，同类中按实时速率降序
        interfaces.sort_by(|a, b| {
            let av = is_virtual_interface(&a.name);
            let bv = is_virtual_interface(&b.name);
            av.cmp(&bv)
                .then_with(|| (b.rx_bps + b.tx_bps).cmp(&(a.rx_bps + a.tx_bps)))
        });

        let (eff_rx_d, eff_tx_d, resolved_active_iface) = if use_all {
            // "all" 模式优先仅汇总物理网卡，防止 VPN/TUN/WSL 虚拟网卡导致 2x 重复计数
            if has_physical {
                (phys_rx_total, phys_tx_total, "all".to_string())
            } else {
                (all_rx_total, all_tx_total, "all".to_string())
            }
        } else if use_auto {
            let chosen = self.resolve_auto_interface(&net_deltas, dt);
            if let Some(name) = chosen {
                let (rx_d, tx_d, _, _) = net_deltas.get(&name).copied().unwrap_or((0, 0, 0, false));
                (rx_d, tx_d, name)
            } else {
                (0, 0, "auto".to_string())
            }
        } else {
            (selected_rx_delta, selected_tx_delta, selected_interface.to_string())
        };
        let net_rx_bps = ((eff_rx_d as f64) / dt).round() as u64;
        let net_tx_bps = ((eff_tx_d as f64) / dt).round() as u64;

        // 进程排行与全系统磁盘 IO 聚合
        let core_count = self.system.cpus().len().max(1) as f32;
        let mut disk_read_total = 0u64;
        let mut disk_write_total = 0u64;
        let mut procs: Vec<ProcessMetric> = self
            .system
            .processes()
            .values()
            .map(|p| {
                let du = p.disk_usage();
                let r_bps = ((du.read_bytes as f64) / dt).round() as u64;
                let w_bps = ((du.written_bytes as f64) / dt).round() as u64;
                disk_read_total = disk_read_total.saturating_add(r_bps);
                disk_write_total = disk_write_total.saturating_add(w_bps);
                ProcessMetric {
                    pid: p.pid().as_u32(),
                    name: p.name().to_string_lossy().to_string(),
                    cpu_percent: (p.cpu_usage() / core_count).clamp(0.0, 100.0),
                    memory_bytes: p.memory(),
                    disk_read_bps: r_bps,
                    disk_write_bps: w_bps,
                }
            })
            .collect();

        procs.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
        });
        procs.truncate(15);

        let mut disk_total = 0u64;
        let mut disk_used = 0u64;
        for d in &self.disks {
            disk_total = disk_total.saturating_add(d.total_space());
            disk_used = disk_used.saturating_add(d.total_space().saturating_sub(d.available_space()));
        }

        let mut sensors = Vec::new();
        let mut cpu_temp_c: Option<f32> = None;
        for c in &self.components {
            if let Some(temp) = c.temperature() {
                if temp.is_finite() && temp > 1.0 && temp < 150.0 {
                    let label = c.label().to_string();
                    let lower = label.to_ascii_lowercase();
                    if cpu_temp_c.is_none()
                        && (lower.contains("cpu")
                            || lower.contains("package")
                            || lower.contains("core")
                            || lower.contains("tctl")
                            || lower.contains("soc"))
                    {
                        cpu_temp_c = Some(temp);
                    }
                    sensors.push(SensorMetric { label, temp_c: temp });
                }
            }
        }
        if cpu_temp_c.is_none() {
            cpu_temp_c = sensors.first().map(|s| s.temp_c);
        }

        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        self.history.push_back(HistoryPoint {
            ts_ms,
            cpu: cpu_usage,
            mem: mem_usage,
            rx_bps: net_rx_bps,
            tx_bps: net_tx_bps,
            disk_bps: disk_read_total.saturating_add(disk_write_total),
        });
        while self.history.len() > 60 {
            self.history.pop_front();
        }

        let snap = MetricsSnapshot {
            timestamp_ms: ts_ms,
            cpu_usage,
            cpu_cores,
            cpu_brand: self.cpu_brand.clone(),
            mem_used_bytes: mem_used,
            mem_total_bytes: mem_total,
            mem_usage,
            swap_used_bytes: swap_used,
            swap_total_bytes: swap_total,
            net_rx_bps,
            net_tx_bps,
            active_interface: resolved_active_iface,
            interfaces,
            disk_read_bps: disk_read_total,
            disk_write_bps: disk_write_total,
            disk_used_bytes: disk_used,
            disk_total_bytes: disk_total,
            cpu_temp_c,
            gpu_usage: self.last_gpu_usage,
            sensors,
            top_processes: procs,
            history: self.history.iter().cloned().collect(),
            uptime_secs: System::uptime(),
        };

        (snap, eff_rx_d, eff_tx_d)
    }
}


impl MetricsCollector {
    /// 业内最佳实践自动选卡：
    /// 1) 优先锁定系统默认路由的物理网卡（过滤 TUN/WSL/Hyper-V/VMware/Docker 等虚拟适配器）；
    /// 2) 若默认路由被代理 TUN 接管，则自动回落至最活跃的真实物理网卡，避免虚高与乱跳；
    /// 3) 防抖粘滞（Hysteresis）：仅当另一张物理网卡连续 3 个采样周期流量显著高于当前网卡（>2x 且 >64 KB/s）才切换；
    /// 4) 空载时保持当前锁定网卡不漂移。
    fn resolve_auto_interface(
        &mut self,
        net_deltas: &HashMap<String, (u64, u64, u64, bool)>,
        dt: f64,
    ) -> Option<String> {
        if net_deltas.is_empty() {
            return None;
        }

        // 检查已锁定网卡是否依然在线
        if let Some(ref sticky) = self.sticky_auto_iface {
            if !net_deltas.contains_key(sticky) {
                self.sticky_auto_iface = None;
                self.challenger_iface = None;
                self.challenger_streak = 0;
            }
        }

        // 若尚未锁定，优先用系统默认路由物理网卡；否则选累计流量最大的物理网卡；再兜底所有网卡
        if self.sticky_auto_iface.is_none() {
            if let Some(ref def_name) = self.default_route_iface {
                if let Some(&(_, _, _, is_virt)) = net_deltas.get(def_name) {
                    if !is_virt {
                        self.sticky_auto_iface = Some(def_name.clone());
                    }
                }
            }
        }

        if self.sticky_auto_iface.is_none() {
            let best_phys = net_deltas
                .iter()
                .filter(|(_, &(_, _, _, is_virt))| !is_virt)
                .max_by_key(|(_, &(rx, tx, total, _))| (rx.saturating_add(tx), total))
                .map(|(k, _)| k.clone());

            self.sticky_auto_iface = best_phys.or_else(|| {
                // 全机无物理网卡时，优先默认路由虚拟网卡，再选最活跃虚拟网卡
                self.default_route_iface
                    .as_ref()
                    .filter(|n| net_deltas.contains_key(*n))
                    .cloned()
                    .or_else(|| {
                        net_deltas
                            .iter()
                            .max_by_key(|(_, &(rx, tx, total, _))| (rx.saturating_add(tx), total))
                            .map(|(k, _)| k.clone())
                    })
            });
        }

        let current = self.sticky_auto_iface.clone()?;
        let (cur_rx, cur_tx, _, cur_virt) = net_deltas.get(&current).copied().unwrap_or((0, 0, 0, false));
        let cur_bps = ((cur_rx.saturating_add(cur_tx) as f64) / dt) as u64;

        // 寻找物理网卡中的最强挑战者（若当前已经是虚拟网卡，允许任何有流量的物理网卡立即接管）
        let best_phys_candidate = net_deltas
            .iter()
            .filter(|(k, &(_, _, _, is_virt))| !is_virt && *k != &current)
            .max_by_key(|(_, &(rx, tx, _, _))| rx.saturating_add(tx))
            .map(|(k, &(rx, tx, _, _))| (k.clone(), ((rx.saturating_add(tx) as f64) / dt) as u64));

        if let Some((cand_name, cand_bps)) = best_phys_candidate {
            if cur_virt && cand_bps > 1024 {
                self.sticky_auto_iface = Some(cand_name);
                self.challenger_iface = None;
                self.challenger_streak = 0;
            } else if cand_bps > 65_536 && cand_bps > cur_bps.saturating_mul(2) {
                if self.challenger_iface.as_deref() == Some(cand_name.as_str()) {
                    self.challenger_streak = self.challenger_streak.saturating_add(1);
                } else {
                    self.challenger_iface = Some(cand_name.clone());
                    self.challenger_streak = 1;
                }
                if self.challenger_streak >= 3 {
                    self.sticky_auto_iface = Some(cand_name);
                    self.challenger_iface = None;
                    self.challenger_streak = 0;
                }
            } else {
                self.challenger_iface = None;
                self.challenger_streak = 0;
            }
        } else {
            self.challenger_iface = None;
            self.challenger_streak = 0;
        }

        self.sticky_auto_iface.clone()
    }
}

pub fn is_loopback_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "lo" || lower.starts_with("lo0") || lower.contains("loopback")
}

pub fn is_virtual_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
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
    // 常见 Linux/VPN 短前缀：tun0, tap0, wg0, br-xxxx, ztXXXX, meta
    lower == "meta"
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("wg")
        || lower.starts_with("br-")
        || lower.starts_with("zt")
}

#[cfg(windows)]
fn detect_default_route_interface() -> Option<String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToAlias, GetBestInterface,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;

    unsafe {
        // 8.8.8.8（网络字节序）用于查询系统默认外网路由出口网卡索引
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
        let len = alias_buf.iter().position(|&c| c == 0).unwrap_or(alias_buf.len());
        let name = String::from_utf16_lossy(&alias_buf[..len]).trim().to_string();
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

#[cfg(test)]
mod tests {
    use super::*;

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

        // 即使 Clash TUN 流量更大，自动模式仍锁定物理网卡 WLAN
        let mut deltas = HashMap::new();
        deltas.insert("WLAN".to_string(), (50_000, 10_000, 1_000_000, false));
        deltas.insert("Clash".to_string(), (500_000, 100_000, 2_000_000, true));
        deltas.insert("以太网".to_string(), (0, 0, 500_000, false));
        assert_eq!(collector.resolve_auto_interface(&deltas, 1.0).as_deref(), Some("WLAN"));

        // 另一张物理网卡连续 2 次高流量不会立刻切走（防抖）
        deltas.insert("以太网".to_string(), (300_000, 50_000, 850_000, false));
        assert_eq!(collector.resolve_auto_interface(&deltas, 1.0).as_deref(), Some("WLAN"));
        assert_eq!(collector.resolve_auto_interface(&deltas, 1.0).as_deref(), Some("WLAN"));
        // 连续第 3 次显著高于当前网卡才平滑切换
        assert_eq!(collector.resolve_auto_interface(&deltas, 1.0).as_deref(), Some("以太网"));
    }
}


struct GpuSampler {
    #[cfg(windows)]
    query: isize,
    #[cfg(windows)]
    counter: isize,
    #[cfg(windows)]
    primed: bool,
}

impl GpuSampler {
    fn new() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Performance::{
                PdhAddEnglishCounterW, PdhCollectQueryData, PdhOpenQueryW,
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
                    }
                }
            }
            return Self {
                query,
                counter,
                primed,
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
                let mut buf_size: u32 = 0;
                let mut item_count: u32 = 0;
                let _ = PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    std::ptr::null_mut(),
                );
                if buf_size == 0 || item_count == 0 {
                    return Some(0.0);
                }
                let elem_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                let alloc_elems = (buf_size as usize + elem_size - 1) / elem_size;
                let mut buf: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![std::mem::zeroed(); alloc_elems.max(1)];
                let status = PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    buf.as_mut_ptr(),
                );
                if status != 0 {
                    return None;
                }
                let mut sum = 0.0f64;
                for item in buf.iter().take(item_count as usize) {
                    if item.FmtValue.CStatus == 0 {
                        let v = item.FmtValue.Anonymous.doubleValue;
                        if v.is_finite() && v > 0.0 {
                            sum += v;
                        }
                    }
                }
                return Some((sum as f32).clamp(0.0, 100.0));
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
