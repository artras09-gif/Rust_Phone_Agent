//! Прямой доступ к интерфейсу аксессуара (AOA) через WinUSB.
//!
//! libusb открывает все WinUSB-интерфейсы составного устройства, поэтому
//! сервер ADB, удерживающий интерфейс ADB, закрывает доступ к каналу
//! аксессуара. Здесь открывается только узел интерфейса аксессуара.

use std::ffi::{c_void, OsStr};
use std::mem::{offset_of, size_of, size_of_val};
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::Mutex;
use std::time::Duration;
use windows_sys::core::{BOOL, GUID};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, SetupDiGetDevicePropertyW,
    DIGCF_ALLCLASSES, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_InstanceId, DEVPKEY_Device_LocationPaths,
};
use windows_sys::Win32::Devices::Usb::{
    WinUsb_ControlTransfer, WinUsb_Free, WinUsb_Initialize, WinUsb_QueryInterfaceSettings,
    WinUsb_QueryPipe, WinUsb_ReadPipe, WinUsb_ResetPipe, WinUsb_SetPipePolicy, WinUsb_WritePipe,
    ALLOW_PARTIAL_READS, AUTO_CLEAR_STALL, PIPE_TRANSFER_TIMEOUT, USB_INTERFACE_DESCRIPTOR,
    WINUSB_INTERFACE_HANDLE, WINUSB_PIPE_INFORMATION, WINUSB_SETUP_PACKET,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, DEVPROPKEY, ERROR_NO_MORE_ITEMS, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Класс интерфейса устройства, который создаёт драйвер WinUSB.
const WINUSB_CLASS: u128 = 0xdee824ef_729b_4a0e_9c14_b7117d33a817;
const WINUSB_CLASS_TEXT: &str = "{dee824ef-729b-4a0e-9c14-b7117d33a817}";
/// USBD_PIPE_TYPE_BULK из usbdi.h.
const BULK: i32 = 2;

/// Открытый интерфейс аксессуара: файловый дескриптор, дескриптор WinUSB и
/// каналы Bulk. WinUSB сам завершает синхронные передачи по таймауту канала.
pub struct WinUsb {
    file: HANDLE,
    usb: WINUSB_INTERFACE_HANDLE,
    busy: Mutex<()>,
    pub input: u8,
    pub output: u8,
}

// Дескрипторы принадлежат только этому значению, а все операции с ними
// выполняются под `busy`.
unsafe impl Send for WinUsb {}
unsafe impl Sync for WinUsb {}

impl Drop for WinUsb {
    fn drop(&mut self) {
        unsafe {
            WinUsb_Free(self.usb);
            CloseHandle(self.file);
        }
    }
}

/// Открывает интерфейс аксессуара телефона `vid`/`pid`, который стоит на
/// цепочке портов `ports` и имеет номер `interface`.
pub fn open(vid: u16, pid: u16, ports: &[u8], interface: u8) -> Result<WinUsb> {
    if ports.is_empty() {
        return Err("Не определена цепочка портов USB".into());
    }
    let location = physical_location(vid, pid, ports)?;
    let mut path = find(vid, pid, &location, interface)?;
    path.push(0);
    let file = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        )
    };
    if file == INVALID_HANDLE_VALUE {
        return Err(failure("CreateFileW", unsafe { GetLastError() }));
    }
    unsafe { initialize(file, interface) }
}

impl WinUsb {
    pub fn read(&self, buffer: &mut [u8], timeout: Duration) -> Result<usize> {
        self.transfer(Some((self.input, timeout)), |transferred| unsafe {
            WinUsb_ReadPipe(
                self.usb,
                self.input,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                transferred,
                ptr::null(),
            )
        })
    }

    pub fn write(&self, data: &[u8], timeout: Duration) -> Result<usize> {
        self.transfer(Some((self.output, timeout)), |transferred| unsafe {
            WinUsb_WritePipe(
                self.usb,
                self.output,
                data.as_ptr(),
                data.len() as u32,
                transferred,
                ptr::null(),
            )
        })
    }

    pub fn control(
        &self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &mut [u8],
    ) -> Result<usize> {
        let setup = WINUSB_SETUP_PACKET {
            RequestType: request_type,
            Request: request,
            Value: value,
            Index: index,
            Length: data.len() as u16,
        };
        // WinUSB applies its control-pipe deadline to this synchronous request.
        self.transfer(None, |transferred| unsafe {
            WinUsb_ControlTransfer(
                self.usb,
                setup,
                data.as_mut_ptr(),
                data.len() as u32,
                transferred,
                ptr::null(),
            )
        })
    }

    /// Сбрасывает канал: WinUSB снимает остановку и обнуляет счётчик данных.
    pub fn clear_halt(&self, pipe: u8) -> Result<()> {
        let _busy = self
            .busy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if unsafe { WinUsb_ResetPipe(self.usb, pipe) } == 0 {
            return Err(failure("WinUsb_ResetPipe", unsafe { GetLastError() }));
        }
        Ok(())
    }

    fn transfer(
        &self,
        timeout: Option<(u8, Duration)>,
        call: impl FnOnce(*mut u32) -> BOOL,
    ) -> Result<usize> {
        let _busy = self
            .busy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut transferred = 0u32;
        if let Some((pipe, timeout)) = timeout {
            let millis = timeout_millis(timeout);
            let configured = unsafe {
                WinUsb_SetPipePolicy(
                    self.usb,
                    pipe,
                    PIPE_TRANSFER_TIMEOUT,
                    size_of_val(&millis) as u32,
                    &millis as *const u32 as *const c_void,
                )
            };
            if configured == 0 {
                return Err(failure("Таймаут WinUSB", unsafe { GetLastError() }));
            }
        }
        if call(&mut transferred) == 0 {
            return Err(failure("Обмен WinUSB", unsafe { GetLastError() }));
        }
        Ok(transferred as usize)
    }
}

fn timeout_millis(timeout: Duration) -> u32 {
    timeout
        .as_nanos()
        .div_ceil(1_000_000)
        .clamp(1, u32::MAX as u128) as u32
}

fn physical_location(vid: u16, pid: u16, ports: &[u8]) -> Result<String> {
    let usb: Vec<u16> = "USB\0".encode_utf16().collect();
    let prefix = format!("USB\\VID_{vid:04X}&PID_{pid:04X}\\");
    let mut locations = Vec::new();
    unsafe {
        // Inspect physical USB nodes regardless of the driver on their interfaces.
        let set = SetupDiGetClassDevsW(
            ptr::null(),
            usb.as_ptr(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_ALLCLASSES,
        );
        if set == -1isize {
            return Err(failure("Перечисление устройств USB", GetLastError()));
        }
        for index in 0.. {
            let mut info = SP_DEVINFO_DATA::default();
            info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, index, &mut info) == 0 {
                let error = GetLastError();
                if error != ERROR_NO_MORE_ITEMS {
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(failure("Перечисление устройств USB", error));
                }
                break;
            }
            let Some(id) = property(set, &info, &DEVPKEY_Device_InstanceId)
                .into_iter()
                .next()
            else {
                SetupDiDestroyDeviceInfoList(set);
                return Err("Windows не вернула идентификатор устройства USB".into());
            };
            if id.to_ascii_uppercase().starts_with(&prefix) {
                locations.push(location_path(set, &info));
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    unique_physical_location(locations, ports)
}

fn unique_physical_location(locations: Vec<Option<String>>, ports: &[u8]) -> Result<String> {
    let mut selected = None;
    for location in locations {
        let location = location.ok_or("Физический путь аксессуара USB неизвестен")?;
        if usb_ports(&location).as_deref() == Some(ports) {
            if selected.is_some() {
                return Err("Одинаковая цепочка портов на нескольких USB-контроллерах".into());
            }
            selected = Some(location);
        }
    }
    selected.ok_or_else(|| "Физическое устройство аксессуара USB не найдено".into())
}

/// Ищет интерфейс аксессуара на полном пути выбранного физического устройства.
fn find(vid: u16, pid: u16, location: &str, interface: u8) -> Result<Vec<u16>> {
    let class = GUID::from_u128(WINUSB_CLASS);
    let mut nodes: Vec<(String, Vec<u16>)> = Vec::new();
    unsafe {
        let set = SetupDiGetClassDevsW(
            &class,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set == -1isize {
            return Err(failure("SetupDiGetClassDevsW", GetLastError()));
        }
        for index in 0.. {
            let mut data = SP_DEVICE_INTERFACE_DATA::default();
            data.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, ptr::null(), &class, index, &mut data) == 0 {
                let error = GetLastError();
                if error != ERROR_NO_MORE_ITEMS {
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(failure("Перечисление интерфейсов WinUSB", error));
                }
                break;
            }
            let Some((path, info)) = details(set, &data) else {
                continue;
            };
            let Some(id) = property(set, &info, &DEVPKEY_Device_InstanceId)
                .into_iter()
                .next()
            else {
                continue;
            };
            if !is_node(&id, vid, pid, interface) || nodes.iter().any(|(known, _)| *known == id) {
                continue;
            }
            if location_path(set, &info).as_deref() != Some(location) {
                continue;
            }
            let path = if usable(&path) {
                path
            } else {
                device_path(&id)
            };
            nodes.push((id, path));
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    match nodes.len() {
        1 => Ok(nodes.remove(0).1),
        0 => Err("Узел WinUSB интерфейса аксессуара не найден".into()),
        _ => Err("Найдено несколько узлов WinUSB интерфейса аксессуара".into()),
    }
}

/// Путь интерфейса устройства и данные узла, которому он принадлежит.
unsafe fn details(
    set: HDEVINFO,
    data: &SP_DEVICE_INTERFACE_DATA,
) -> Option<(Vec<u16>, SP_DEVINFO_DATA)> {
    let mut required = 0u32;
    SetupDiGetDeviceInterfaceDetailW(
        set,
        data,
        ptr::null_mut(),
        0,
        &mut required,
        ptr::null_mut(),
    );
    if required < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
        return None;
    }
    let mut buffer = vec![0u32; required.div_ceil(4) as usize];
    let detail = buffer.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
    (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
    let mut info = SP_DEVINFO_DATA::default();
    info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
    if SetupDiGetDeviceInterfaceDetailW(
        set,
        data,
        detail,
        (buffer.len() * 4) as u32,
        &mut required,
        &mut info,
    ) == 0
    {
        return None;
    }
    let start = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
    let units = (buffer.as_ptr() as *const u8).add(start) as *const u16;
    let count = (buffer.len() * 4 - start) / 2;
    let path: Vec<u16> = (0..count)
        .map(|i| units.add(i).read())
        .take_while(|unit| *unit != 0)
        .collect();
    (!path.is_empty()).then_some((path, info))
}

/// Строковое свойство узла или список строк, разделённых NUL.
unsafe fn property(set: HDEVINFO, info: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Vec<String> {
    let mut buffer = [0u16; 512];
    let mut kind = 0u32;
    let mut required = 0u32;
    if SetupDiGetDevicePropertyW(
        set,
        info,
        key,
        &mut kind,
        buffer.as_mut_ptr() as *mut u8,
        size_of_val(&buffer) as u32,
        &mut required,
        0,
    ) == 0
    {
        return Vec::new();
    }
    buffer[..(required as usize / 2).min(buffer.len())]
        .split(|unit| *unit == 0)
        .take_while(|text| !text.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

/// `USB\VID_xxxx&PID_yyyy&MI_zz\…` — интерфейс `zz` составного устройства;
/// `USB\VID_xxxx&PID_yyyy\…` — всё устройство, где аксессуар — интерфейс 0.
fn is_node(id: &str, vid: u16, pid: u16, interface: u8) -> bool {
    let upper = id.to_ascii_uppercase();
    let Some(rest) = upper.strip_prefix(&format!("USB\\VID_{vid:04X}&PID_{pid:04X}")) else {
        return false;
    };
    match rest.strip_prefix("&MI_") {
        Some(rest) => {
            let bytes = rest.as_bytes();
            bytes.len() >= 3
                && bytes[2] == b'\\'
                && bytes[..2].iter().all(u8::is_ascii_hexdigit)
                && u8::from_str_radix(&rest[..2], 16) == Ok(interface)
        }
        None => rest.starts_with('\\') && interface == 0,
    }
}

unsafe fn location_path(set: HDEVINFO, info: &SP_DEVINFO_DATA) -> Option<String> {
    property(set, info, &DEVPKEY_Device_LocationPaths)
        .into_iter()
        .find_map(|path| physical_path(&path).map(str::to_ascii_uppercase))
}

fn physical_path(path: &str) -> Option<&str> {
    let (parent, interface) = path.rsplit_once('#')?;
    let path = if interface.starts_with("USBMI(") {
        parent
    } else {
        path
    };
    usb_ports(path)?;
    Some(path)
}

/// `PCIROOT(0)#PCI(0014)#USBROOT(0)#USB(11)#USB(4)#USB(1)` → `11.4.1`.
fn usb_ports(paths: &str) -> Option<Vec<u8>> {
    let (_, address) = paths.split_once("#USBROOT(")?;
    let (_, tail) = address.split_once(")#")?;
    let ports: Vec<u8> = tail
        .split('#')
        .map(|segment| {
            segment
                .strip_prefix("USB(")?
                .strip_suffix(')')?
                .parse()
                .ok()
        })
        .collect::<Option<_>>()?;
    (!ports.is_empty()).then_some(ports)
}

/// Пригоден ли путь, прочитанный из набора устройств.
fn usable(path: &[u16]) -> bool {
    let text = String::from_utf16_lossy(path).to_ascii_lowercase();
    text.starts_with("\\\\?\\") && text.ends_with(WINUSB_CLASS_TEXT)
}

/// Путь интерфейса устройства: `\\?\<идентификатор узла>#<GUID класса>`.
fn device_path(id: &str) -> Vec<u16> {
    let text = format!(
        "\\\\?\\{}#{}",
        id.to_ascii_lowercase().replace('\\', "#"),
        WINUSB_CLASS_TEXT
    );
    OsStr::new(&text).encode_wide().collect()
}

/// Создаёт дескриптор WinUSB. При любой ошибке `file` закрывается.
unsafe fn initialize(file: HANDLE, interface: u8) -> Result<WinUsb> {
    let mut usb: WINUSB_INTERFACE_HANDLE = ptr::null_mut();
    if WinUsb_Initialize(file, &mut usb) == 0 {
        let code = GetLastError();
        CloseHandle(file);
        return Err(failure("WinUsb_Initialize", code));
    }
    let mut handle = WinUsb {
        file,
        usb,
        busy: Mutex::new(()),
        input: 0,
        output: 0,
    };
    let (input, output) = pipes(usb, interface)?;
    handle.input = input;
    handle.output = output;
    Ok(handle)
}

/// Проверяет, что открыт именно интерфейс аксессуара, и находит каналы Bulk.
/// Первый интерфейс WinUSB заявляет при инициализации; набор политик каналов
/// повторяет libusb.
unsafe fn pipes(usb: WINUSB_INTERFACE_HANDLE, interface: u8) -> Result<(u8, u8)> {
    let mut alt = USB_INTERFACE_DESCRIPTOR::default();
    if WinUsb_QueryInterfaceSettings(usb, 0, &mut alt) == 0 {
        return Err(failure("WinUsb_QueryInterfaceSettings", GetLastError()));
    }
    if (
        alt.bInterfaceClass,
        alt.bInterfaceSubClass,
        alt.bInterfaceProtocol,
    ) != (0xff, 0xff, 0x00)
        || alt.bInterfaceNumber != interface
    {
        return Err("Узел WinUSB не является интерфейсом аксессуара".into());
    }
    let mut input = None;
    let mut output = None;
    for index in 0..alt.bNumEndpoints {
        let mut pipe = WINUSB_PIPE_INFORMATION::default();
        if WinUsb_QueryPipe(usb, 0, index, &mut pipe) != 0 && pipe.PipeType == BULK {
            if pipe.PipeId & 0x80 == 0 {
                output.get_or_insert(pipe.PipeId);
            } else {
                input.get_or_insert(pipe.PipeId);
            }
        }
    }
    let (Some(input), Some(output)) = (input, output) else {
        return Err("У интерфейса аксессуара нет каналов Bulk".into());
    };
    let enabled = 1u8;
    for policy in [ALLOW_PARTIAL_READS, AUTO_CLEAR_STALL] {
        WinUsb_SetPipePolicy(
            usb,
            input,
            policy,
            size_of_val(&enabled) as u32,
            &enabled as *const u8 as *const c_void,
        );
    }
    Ok((input, output))
}

fn failure(what: &str, code: u32) -> Box<dyn std::error::Error> {
    format!("{what} · код {code}").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winusb_timeouts_never_disable_the_driver_deadline() {
        assert_eq!(timeout_millis(Duration::ZERO), 1);
        assert_eq!(timeout_millis(Duration::from_micros(1001)), 2);
        assert_eq!(timeout_millis(Duration::from_secs(4)), 4000);
        assert_eq!(timeout_millis(Duration::MAX), u32::MAX);
    }

    #[test]
    fn topology_keeps_the_controller_and_normalizes_the_interface_path() {
        let first = "PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(4)";
        let second = "PCIROOT(0)#PCI(0800)#USBROOT(0)#USB(4)";
        assert_eq!(physical_path(&format!("{first}#USBMI(0)")), Some(first));
        assert_eq!(
            unique_physical_location(vec![Some(first.into())], &[4]).unwrap(),
            first
        );
        assert!(
            unique_physical_location(vec![Some(first.into()), Some(second.into())], &[4]).is_err()
        );
        assert!(unique_physical_location(vec![Some(first.into()), None], &[4]).is_err());
    }

    #[test]
    fn location_paths_give_the_port_chain() {
        assert_eq!(
            usb_ports("PCIROOT(0)#PCI(0014)#USBROOT(0)#USB(11)#USB(4)#USB(1)"),
            Some(vec![11, 4, 1])
        );
        assert_eq!(
            usb_ports("PCIROOT(0)#PCI(0014)#USBROOT(0)#USB(3)"),
            Some(vec![3])
        );
        assert_eq!(usb_ports("PCIROOT(0)#PCI(0014)#USBROOT(0)"), None);
    }

    #[test]
    fn node_identity_selects_the_accessory_interface() {
        assert!(is_node(
            "USB\\VID_18D1&PID_2D01&MI_00\\8&348B1ABC&0&0000",
            0x18d1,
            0x2d01,
            0
        ));
        assert!(!is_node(
            "USB\\VID_18D1&PID_2D01&MI_01\\8&348B1ABC&0&0001",
            0x18d1,
            0x2d01,
            0
        ));
        assert!(!is_node(
            "USB\\VID_18D1&PID_2D01&MI_00\\8&348B1ABC&0&0000",
            0x18d1,
            0x2d00,
            0
        ));
        assert!(is_node(
            "USB\\VID_18D1&PID_2D00\\A1B2C3D4",
            0x18d1,
            0x2d00,
            0
        ));
        assert!(!is_node(
            "USB\\VID_18D1&PID_2D00\\A1B2C3D4",
            0x18d1,
            0x2d00,
            1
        ));
    }

    #[test]
    fn interface_path_is_built_from_the_node_identity() {
        let path = String::from_utf16_lossy(&device_path(
            "USB\\VID_18D1&PID_2D01&MI_00\\8&348B1ABC&0&0000",
        ));
        assert_eq!(
            path,
            "\\\\?\\usb#vid_18d1&pid_2d01&mi_00#8&348b1abc&0&0000#{dee824ef-729b-4a0e-9c14-b7117d33a817}"
        );
    }
}
