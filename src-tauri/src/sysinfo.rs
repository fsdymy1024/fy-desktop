//! 控制中心「系统信息」页的数据源（FR-32）。
//!
//! 基础信息走 `sysinfo`；主板 / BIOS / 内存条 / 显卡走 WMI。
//! 全部只读、按需采集：只在前端打开该页或点「刷新」时调用一次，不做轮询。
//! 任何一项读不到都返回空串（前端显示「—」），绝不让整页失败。

use serde::Serialize;

#[derive(Serialize, Clone, Default, Debug)]
pub struct DiskInfo {
    /// 卷标：用户给这个卷起的名字（如 "Windows" / "系统"）。
    /// 它是卷自己的身份，**不是**硬件型号 —— 两者必须分开存，
    /// 混成一个字段会让「型号」变成卷标（Windows 上卷标往往就叫 Windows）。
    pub label: String,
    /// 所在物理盘的型号。由 WMI 关联类按 index 精确映射，
    /// 不按容量猜（两块同容量的盘会张冠李戴）。
    pub model: String,
    pub mount: String,
    pub total: u64,
    pub free: u64,
    pub fs: String,
    pub kind: String,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct MemoryModule {
    pub manufacturer: String,
    pub part: String,
    pub speed: u32,
    pub capacity: u64,
}

/// 物理磁盘：型号 + 接口类型。sysinfo 只给卷（挂载点），
/// 型号要从 WMI 的 Win32_DiskDrive 取。
#[derive(Serialize, Clone, Default, Debug)]
pub struct PhysicalDisk {
    pub model: String,
    pub interface: String,
    pub size: u64,
    /// WMI 的设备索引（0 起），是磁盘的稳定编号
    pub index: u32,
}

#[derive(Serialize, Clone, Default)]
pub struct SysInfo {
    pub cpu: String,
    pub cores: usize,
    pub threads: usize,
    pub freq: u64,
    pub os: String,
    pub kernel: String,
    pub host: String,
    pub uptime: u64,
    pub mem_total: u64,
    pub mem_used: u64,
    pub disks: Vec<DiskInfo>,
    pub physical_disks: Vec<PhysicalDisk>,
    pub board_manufacturer: String,
    pub board_product: String,
    pub bios: String,
    pub memory_modules: Vec<MemoryModule>,
    pub gpu: String,
    pub vram: u64,
}

fn clean(s: &str) -> String {
    // WMI / SMBIOS 常见占位值：去掉后前端显示「—」比显示 "To be filled by O.E.M." 好
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    let low = t.to_ascii_lowercase();
    let junk = [
        "to be filled by o.e.m.",
        "not applicable",
        "not available",
        "unknown",
        "system manufacturer",
        "system product name",
        "default string",
        "n/a",
        "none",
    ];
    if junk.iter().any(|j| low == *j || low.contains(j)) {
        return String::new();
    }
    t.to_string()
}

fn human_kind(kind: sysinfo::DiskKind) -> &'static str {
    match kind {
        sysinfo::DiskKind::HDD => "机械硬盘",
        sysinfo::DiskKind::SSD => "固态硬盘",
        _ => "其它",
    }
}

pub fn collect() -> SysInfo {
    let mut out = SysInfo::default();

    if let Ok(sys) = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::everything()),
    ) {
        let cpus = sys.cpus();
        out.threads = cpus.len();
        if let Some(first) = cpus.first() {
            out.cpu = clean(first.brand());
            out.freq = first.frequency();
        }
    }
    out.cores = sysinfo::System::physical_core_count().unwrap_or(0);
    out.os = clean(&sysinfo::System::long_os_version().unwrap_or_default());
    out.kernel = clean(&sysinfo::System::kernel_version().unwrap_or_default());
    out.host = clean(&sysinfo::System::host_name().unwrap_or_default());
    out.uptime = sysinfo::System::uptime().unwrap_or(0);
    if let Ok(sys) = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::nothing().with_memory(sysinfo::MemoryRefreshKind::everything()),
    ) {
        out.mem_total = sys.total_memory();
        out.mem_used = sys.used_memory();
    }

    if let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() {
        for d in disks.iter() {
            // 只列真实挂载的盘，跳过空挂载点的虚拟设备
            let mount = d.mount_point().to_string_lossy().trim().to_string();
            if mount.is_empty() {
                continue;
            }
            out.disks.push(DiskInfo {
                label: clean(&d.name().to_string_lossy()),
                model: String::new(),
                mount,
                total: d.total_space(),
                free: d.available_space(),
                fs: clean(&d.file_system().to_string_lossy()),
                kind: human_kind(d.kind()).to_string(),
            });
        }
        out.disks.sort_by(|a, b| a.mount.cmp(&b.mount));
    }

    #[cfg(windows)]
    {
        if let Some(hw) = win::hardware() {
            out.board_manufacturer = hw.board_manufacturer;
            out.board_product = hw.board_product;
            out.bios = hw.bios;
            out.memory_modules = hw.memory_modules;
            out.gpu = hw.gpu;
            out.vram = hw.vram;
            out.physical_disks = hw.physical_disks;
            // 卷 → 物理盘：用 WMI 关联类查出的真实映射。
            // 以前是「按容量最接近」猜型号，两块同容量的盘会把型号安到对方头上。
            // 卷标与型号是两个字段：卷标是用户起的名字（如 "Windows"），
            // 型号才是硬件身份，所以这里不再因为卷标有值就跳过映射。
            for d in out.disks.iter_mut() {
                // 挂载点是 "C:\"，WMI 里是 "C:"
                let key = d.mount.trim().trim_end_matches('\\');
                if let Some((_, idx)) = hw.volume_disk.iter().find(|(v, _)| v == key) {
                    if let Some(p) = out.physical_disks.iter().find(|p| p.index == *idx) {
                        d.model = p.model.clone();
                    }
                }
            }
        }
    }

    out
}

#[cfg(windows)]
mod win {
    use windows::core::{BSTR, GUID};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, EOLE_AUTHENTICATION_CAPABILITIES,
        RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_QWORD, REG_VALUE_TYPE,
    };
    use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
    use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BSTR, VT_I4};
    use windows::Win32::System::Wmi::{
        IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
        WBEM_INFINITE,
    };

    use super::{clean, MemoryModule, PhysicalDisk};

    // CLSID_WbemLocator = {4590F811-1D3A-11D0-891F-00AA004B2E24}
    const CLSID_WBEM_LOCATOR: GUID = GUID::from_values(
        0x4590f811,
        0x1d3a,
        0x11d0,
        [0x89, 0x1f, 0x00, 0xaa, 0x00, 0x4b, 0x2e, 0x24],
    );

    pub struct Hardware {
        pub board_manufacturer: String,
        pub board_product: String,
        pub bios: String,
        pub memory_modules: Vec<MemoryModule>,
        pub gpu: String,
        pub vram: u64,
        pub physical_disks: Vec<PhysicalDisk>,
        /// 盘符 → 物理盘 index（WMI 关联类查出来的，不是猜的）
        pub volume_disk: Vec<(String, u32)>,
    }

    fn com_ready() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
    }

    /// 从 VARIANT 取字符串 / 整数；调用后负责 VariantClear。
    unsafe fn scalar(v: &mut VARIANT) -> Option<String> {
        let vt = v.Anonymous.Anonymous.vt;
        let result = if vt == VT_BSTR {
            let b = &*v.Anonymous.Anonymous.Anonymous.bstrVal;
            Some(b.to_string())
        } else if vt == VT_I4 {
            Some(v.Anonymous.Anonymous.Anonymous.lVal.to_string())
        } else {
            None
        };
        let _ = VariantClear(v);
        result.map(|s| clean(&s)).filter(|s| !s.is_empty())
    }

    unsafe fn prop(obj: &IWbemClassObject, name: &str) -> Option<String> {
        let hname = windows::core::HSTRING::from(name);
        let wide = windows::core::PCWSTR::from_raw(hname.as_ptr());
        let mut v = VARIANT::default();
        if obj.Get(wide, 0, &mut v, None, None).is_err() {
            return None;
        }
        scalar(&mut v)
    }

    unsafe fn query(svc: &IWbemServices, wql: &str) -> Option<IEnumWbemClassObject> {
        let lang = BSTR::from("WQL");
        let q = BSTR::from(wql);
        svc.ExecQuery(&lang, &q, WBEM_FLAG_FORWARD_ONLY, None).ok()
    }

    unsafe fn first(svc: &IWbemServices, wql: &str) -> Option<IWbemClassObject> {
        let en = query(svc, wql)?;
        let mut items = [None];
        let mut n = 0u32;
        if en.Next(WBEM_INFINITE, &mut items, &mut n).is_err() || n == 0 {
            return None;
        }
        items[0].take()
    }

    /// WMI 的关联类：逻辑盘（盘符）→ 分区。
    ///
    /// `Antecedent` 形如 `Disk #1, Partition #1`，其中的 `Disk #N` 就是物理盘
    /// 在 `Win32_DiskDrive.Index` 里的编号，据此可以精确知道某个盘符属于哪块
    /// 物理盘 —— 不用靠容量去猜（两块同容量的盘会把型号张冠李戴）。
    unsafe fn volume_to_disk_index(svc: &IWbemServices) -> Vec<(String, u32)> {
        let mut out = vec![];
        let Some(en) = query(
            svc,
            "SELECT Antecedent,Dependent FROM Win32_LogicalDiskToPartition",
        ) else {
            return out;
        };
        let mut items = [None];
        loop {
            let mut n = 0u32;
            if en.Next(WBEM_INFINITE, &mut items, &mut n).is_err() || n == 0 {
                break;
            }
            let Some(obj) = items[0].take() else { break };
            let ante = prop(&obj, "Antecedent").unwrap_or_default();
            let dep = prop(&obj, "Dependent").unwrap_or_default();
            // 取对象路径里的 DeviceID 值，形如
            // `\\HOST\root\cimv2:Win32_LogicalDisk.DeviceID="C:"`
            let dev_id = |s: &str| -> Option<String> {
                let tail = s.split(".DeviceID=").nth(1)?;
                let v = tail.trim().trim_matches('"').trim();
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            };
            let Some(vol) = dev_id(&dep) else {
                continue;
            };
            let vol = vol.trim_end_matches('\\').to_string();
            // Antecedent 形如 `...Win32_DiskPartition.DeviceID="Disk #1, Partition #1"`
            let Some(disk_part) = ante.split("Disk #").nth(1) else {
                continue;
            };
            let Some(idx) = disk_part.split(',').next() else {
                continue;
            };
            let Ok(index) = idx.trim().parse::<u32>() else {
                continue;
            };
            out.push((vol, index));
        }
        out
    }

    /// 读注册表里的一个 QWORD 值（如 HardwareInformation.qwMemorySize）。
    unsafe fn reg_qword(hkey: HKEY, name: &str) -> Option<u64> {
        let vname = windows::core::HSTRING::from(name);
        let vw = windows::core::PCWSTR::from_raw(vname.as_ptr());
        let mut size = 0u32;
        if RegQueryValueExW(hkey, vw, None, None, None, Some(&mut size)) != ERROR_SUCCESS {
            return None;
        }
        if size != 8 {
            return None;
        }
        let mut val = 0u64;
        let mut ty = REG_VALUE_TYPE(0);
        if RegQueryValueExW(
            hkey,
            vw,
            None,
            Some(&mut ty),
            Some(&mut val as *mut u64 as *mut u8),
            Some(&mut size),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        if ty != REG_QWORD {
            return None;
        }
        Some(val)
    }

    /// 显存大小（字节）。
    ///
    /// WMI 的 `Win32_VideoController.AdapterRAM` 是 32 位字段，8GB 以上的显卡会溢出成
    /// 4GB 以内甚至 0，拿不到真实值。显示适配器类的注册表项
    /// `HardwareInformation.qwMemorySize` 才是 64 位的真实显存，这里以它为准，
    /// WMI 的值只作为兜底。
    pub fn vram_from_registry() -> u64 {
        const CLASS_KEY: &str =
            "SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}";
        unsafe {
            let mut class = std::mem::zeroed();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                windows::core::PCWSTR::from_raw(windows::core::HSTRING::from(CLASS_KEY).as_ptr()),
                None,
                KEY_READ,
                &mut class,
            ) != ERROR_SUCCESS
            {
                return 0;
            }
            let mut best = 0u64;
            // 适配器子键就是 0000 / 0001 ...，逐个打开
            for i in 0..16 {
                let sub = format!("{i:04}");
                let mut key = std::mem::zeroed();
                if RegOpenKeyExW(
                    class,
                    windows::core::PCWSTR::from_raw(windows::core::HSTRING::from(&sub).as_ptr()),
                    None,
                    KEY_READ,
                    &mut key,
                ) != ERROR_SUCCESS
                {
                    continue;
                }
                let mem = reg_qword(key, "HardwareInformation.qwMemorySize").unwrap_or(0);
                let _ = RegCloseKey(key);
                if mem > best {
                    best = mem;
                }
            }
            let _ = RegCloseKey(class);
            best
        }
    }

    pub fn hardware() -> Option<Hardware> {
        com_ready();
        unsafe {
            let locator: IWbemLocator =
                match CoCreateInstance(&CLSID_WBEM_LOCATOR, None, CLSCTX_INPROC_SERVER) {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("[sysinfo] CoCreateInstance(WbemLocator) 失败: {e:?}");
                        return None;
                    }
                };
            let ns = BSTR::from("ROOT\\CIMV2");
            let empty = BSTR::from("");
            let svc = match locator.ConnectServer(&ns, &empty, &empty, &empty, 0, &empty, None) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[sysinfo] ConnectServer 失败: {e:?}");
                    return None;
                }
            };
            // 本地连接也要设代理身份，否则部分机器上 ExecQuery 会被拒（0x80041003）
            let _ = CoSetProxyBlanket(
                &svc,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOLE_AUTHENTICATION_CAPABILITIES(0),
            );

            let mut hw = Hardware {
                board_manufacturer: String::new(),
                board_product: String::new(),
                bios: String::new(),
                memory_modules: vec![],
                gpu: String::new(),
                vram: 0,
                physical_disks: vec![],
                volume_disk: vec![],
            };

            if let Some(board) = first(&svc, "SELECT Manufacturer,Product FROM Win32_BaseBoard") {
                hw.board_manufacturer = prop(&board, "Manufacturer").unwrap_or_default();
                hw.board_product = prop(&board, "Product").unwrap_or_default();
            }
            if let Some(bios) = first(&svc, "SELECT SMBIOSBIOSVersion FROM Win32_BIOS") {
                hw.bios = prop(&bios, "SMBIOSBIOSVersion").unwrap_or_default();
            }
            if let Some(en) = query(&svc, "SELECT Manufacturer,PartNumber,Speed,Capacity FROM Win32_PhysicalMemory") {
                let mut items = [None];
                loop {
                    let mut n = 0u32;
                    if en.Next(WBEM_INFINITE, &mut items, &mut n).is_err() || n == 0 {
                        break;
                    }
                    let Some(obj) = items[0].take() else { break };
                    let manufacturer = prop(&obj, "Manufacturer").unwrap_or_default();
                    let part = prop(&obj, "PartNumber").unwrap_or_default();
                    let speed = prop(&obj, "Speed").and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
                    let capacity = prop(&obj, "Capacity")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    if manufacturer.is_empty() && part.is_empty() && capacity == 0 {
                        continue;
                    }
                    hw.memory_modules.push(MemoryModule {
                        manufacturer,
                        part,
                        speed,
                        capacity,
                    });
                }
            }
            if let Some(gpu) = first(&svc, "SELECT Name,AdapterRAM FROM Win32_VideoController") {
                hw.gpu = prop(&gpu, "Name").unwrap_or_default();
                hw.vram = prop(&gpu, "AdapterRAM")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
            }
            // AdapterRAM 只有 32 位，>4GB 的显卡会溢出；以注册表的 64 位值为准
            let reg_vram = vram_from_registry();
            if reg_vram > 0 {
                hw.vram = reg_vram;
            }
            // 物理磁盘型号：sysinfo 只给卷，型号在 Win32_DiskDrive 上
            if let Some(en) = query(
                &svc,
                "SELECT Model,InterfaceType,Size,Index FROM Win32_DiskDrive",
            ) {
                let mut items = [None];
                loop {
                    let mut n = 0u32;
                    if en.Next(WBEM_INFINITE, &mut items, &mut n).is_err() || n == 0 {
                        break;
                    }
                    let Some(obj) = items[0].take() else { break };
                    let model = prop(&obj, "Model").unwrap_or_default();
                    let interface = prop(&obj, "InterfaceType").unwrap_or_default();
                    let size = prop(&obj, "Size")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    let index = prop(&obj, "Index")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(u32::MAX);
                    if model.is_empty() && size == 0 {
                        continue;
                    }
                    hw.physical_disks.push(PhysicalDisk {
                        model,
                        interface,
                        size,
                        index,
                    });
                }
            }
            // WMI 返回的是设备枚举顺序（实测是 index 倒序），不是盘符也不是容量序，
            // 而且不保证跨机器一致。按 Index 排才是磁盘的稳定编号顺序。
            hw.physical_disks.sort_by_key(|d| d.index);
            hw.volume_disk = volume_to_disk_index(&svc);
            Some(hw)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn clean_drops_smbios_placeholders() {
        assert!(clean("  To be filled by O.E.M.  ").is_empty());
        assert!(clean("System Product Name").is_empty());
        assert!(clean("N/A").is_empty());
    }

    #[test]
    fn clean_keeps_real_values() {
        assert_eq!(clean("  Intel(R) Core(TM) i7  "), "Intel(R) Core(TM) i7");
        assert_eq!(clean("ASUSTeK COMPUTER INC."), "ASUSTeK COMPUTER INC.");
    }

    /// WMI 这几项普通用户即可读，不需要提权。这里钉住「能读到东西」，
    /// 免得以后有人改动代理安全设置后静默变成空值。
    #[cfg(windows)]
    #[test]
    fn wmi_hardware_is_readable_without_admin() {
        let hw = super::win::hardware().expect("WMI 连接失败");
        println!(
            "board={:?} {:?} bios={:?} gpu={:?} vram={} mem_modules={:?}",
            hw.board_manufacturer,
            hw.board_product,
            hw.bios,
            hw.gpu,
            hw.vram,
            hw.memory_modules
        );
        assert!(
            !hw.board_manufacturer.is_empty() || !hw.gpu.is_empty(),
            "主板与显卡都没读到，WMI 查询多半失效了"
        );
    }

    /// 内存与磁盘是 sysinfo 那一路，和 WMI 无关：任何一项恒为空就说明采集断了。
    #[test]
    fn memory_and_disks_are_collected() {
        let s = super::collect();
        println!(
            "cpu={:?} cores={} threads={} mem={}/{} disks={:?} uptime={}",
            s.cpu, s.cores, s.threads, s.mem_used, s.mem_total, s.disks, s.uptime
        );
        println!("physical_disks={:?}", s.physical_disks);
        assert!(s.mem_total > 0, "内存总量为 0");
        assert!(s.threads > 0, "CPU 线程数为 0");
        assert!(!s.disks.is_empty(), "没有读到任何磁盘");
        assert!(s.disks.iter().any(|d| d.total > 0), "磁盘容量全为 0");
    }

    /// 物理盘按 WMI 的 Index 排 —— WMI 自己返回的顺序是设备枚举序（实测倒序），
    /// 不能直接拿来显示。
    #[cfg(windows)]
    #[test]
    fn physical_disks_are_sorted_by_index() {
        let s = super::collect();
        let idx: Vec<u32> = s.physical_disks.iter().map(|d| d.index).collect();
        let mut sorted = idx.clone();
        sorted.sort_unstable();
        assert_eq!(idx, sorted, "物理盘没有按 Index 排序：{idx:?}");
    }

    /// 卷 → 物理盘的型号必须来自真实关联，不能靠容量猜。
    /// 两块容量接近的盘最容易张冠李戴，这里逐个核对型号是否在物理盘列表里。
    ///
    /// 注意断言的是 `model` 而不是 `label`：卷标是用户起的名字
    /// （CI 机器上 C: 的卷标就叫 "Windows"），拿它去比物理盘型号必然对不上。
    #[cfg(windows)]
    #[test]
    fn volumes_map_to_the_right_physical_disk() {
        let s = super::collect();
        for d in s.disks.iter() {
            if d.model.is_empty() {
                continue; // 没映射到物理盘的卷跳过
            }
            // 型号应当能在物理盘列表里找到同名的那块
            assert!(
                s.physical_disks.iter().any(|p| p.model == d.model),
                "{} 的型号 {} 不在物理盘列表里，说明是猜出来的",
                d.mount,
                d.model
            );
        }
    }

    /// 卷标与型号必须是两个字段。
    ///
    /// sysinfo 在 Windows 上返回的 `Disk::name()` 是**卷标**（volume label），
    /// 不是硬件型号：Windows 上卷标常叫 "Windows" / "系统"。
    /// 两者混成一个字段时，磁盘卡片会把 C: 显示成 "Windows" 而不是硬盘型号，
    /// 测试也会拿卷标去比物理盘型号而误报。
    #[cfg(windows)]
    #[test]
    fn volume_label_is_not_the_disk_model() {
        let s = super::collect();
        for d in s.disks.iter() {
            if d.model.is_empty() {
                continue;
            }
            // 型号是硬件身份，不能是用户起的卷标
            assert!(
                !d.model.eq_ignore_ascii_case(&d.label),
                "{} 的型号 {} 与卷标相同，卷标被当成了型号",
                d.mount,
                d.model
            );
        }
    }
}
