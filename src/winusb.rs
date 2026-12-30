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
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, SetupDiGetDevicePropertyW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    HDEVINFO, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_InstanceId, DEVPKEY_Device_LocationInfo, DEVPKEY_Device_LocationPaths,
};
use windows_sys::Win32::Devices::Usb::{
    WinUsb_ControlTransfer, WinUsb_Free, WinUsb_Initialize,
    WinUsb_QueryInterfaceSettings, WinUsb_QueryPipe, WinUsb_ReadPipe, WinUsb_ResetPipe,
    WinUsb_SetPipePolicy, WinUsb_WritePipe, ALLOW_PARTIAL_READS, AUTO_CLEAR_STALL,
    PIPE_TRANSFER_TIMEOUT, USB_INTERFACE_DESCRIPTOR,
    WINUSB_INTERFACE_HANDLE, WINUSB_PIPE_INFORMATION, WINUSB_SETUP_PACKET,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, DEVPROPKEY, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT, ERROR_IO_PENDING,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Класс интерфейса устройства, который создаёт драйвер WinUSB.
const WINUSB_CLASS: u128 = 0xdee824ef_729b_4a0e_9c14_b7117d33a817;
const WINUSB_CLASS_TEXT: &str = "{dee824ef-729b-4a0e-9c14-b7117d33a817}";
/// USBD_PIPE_TYPE_BULK из usbdi.h.
const BULK: i32 = 2;

/// Открытый интерфейс аксессуара: файловый дескриптор, дескриптор WinUSB и
/// каналы Bulk. Обмен идёт в режиме Overlapped с собственным таймаутом.
pub struct WinUsb {
    file: HANDLE,
    usb: WINUSB_INTERFACE_HANDLE,
    event: HANDLE,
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
            CloseHandle(self.event);
        }
    }
}

/// Открывает интерфейс аксессуара телефона `vid`/`pid`, который стоит на
/// цепочке портов `ports` и имеет номер `interface`.
pub fn open(vid: u16, pid: u16, ports: &[u8], interface: u8) -> Result<WinUsb> {
    if ports.is_empty() {
        return Err("Не определена цепочка портов USB".into());
    }
    let mut path = find(vid, pid, ports, interface)?;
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
        self.transfer(timeout, |overlapped, transferred| unsafe {
            WinUsb_ReadPipe(
                self.usb,
                self.input,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                transferred,
                overlapped,
            )
        })
    }

    pub fn write(&self, data: &[u8], timeout: Duration) -> Result<usize> {
        self.transfer(timeout, |overlapped, transferred| unsafe {
            WinUsb_WritePipe(
                self.usb,
                self.output,
                data.as_ptr(),
                data.len() as u32,
                transferred,
                overlapped,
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
        timeout: Duration,
    ) -> Result<usize> {
        let setup = WINUSB_SETUP_PACKET {
            RequestType: request_type,
            Request: request,
            Value: value,
            Index: index,
            Length: data.len() as u16,
        };
        self.transfer(timeout, |overlapped, transferred| unsafe {
            WinUsb_ControlTransfer(
                self.usb,
                setup,
                data.as_mut_ptr(),
                data.len() as u32,
                transferred,
                overlapped,
            )
        })
    }

    /// Сбрасывает канал: WinUSB снимает остановку и обнуляет счётчик данных.
    pub fn clear_halt(&self, pipe: u8) -> Result<()> {
        let _busy = self.busy.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if unsafe { WinUsb_ResetPipe(self.usb, pipe) } == 0 {
            return Err(failure("WinUsb_ResetPipe", unsafe { GetLastError() }));
        }
        Ok(())
    }

    fn transfer(
        &self,
        timeout: Duration,
        call: impl FnOnce(*const OVERLAPPED, *mut u32) -> BOOL,
    ) -> Result<usize> {
        let _busy = self.busy.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut overlapped = OVERLAPPED::default();
        overlapped.hEvent = self.event;
        let mut transferred = 0u32;
        unsafe {
            if ResetEvent(self.event) == 0 {
                return Err(failure("ResetEvent", GetLastError()));
            }
            if call(&overlapped, &mut transferred) != 0 {
                return Ok(transferred as usize);
            }
            let code = GetLastError();
            if code != ERROR_IO_PENDING {
                return Err(failure("Обмен WinUSB", code));
            }
            let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
            let wait = WaitForSingleObject(self.event, millis);
            if wait == WAIT_TIMEOUT {
                CancelIoEx(self.file, &overlapped);
                // Ядро владеет OVERLAPPED до завершения отменённого запроса.
                let mut cancelled = 0u32;
                GetOverlappedResult(self.file, &overlapped, &mut cancelled, 1);
                return Err("Таймаут обмена USB".into());
            }
            if wait != WAIT_OBJECT_0
                || GetOverlappedResult(self.file, &overlapped, &mut transferred, 0) == 0
            {
                return Err(failure("Обмен WinUSB", GetLastError()));
            }
        }
        Ok(transferred as usize)
    }
}

/// Ищет единственный узел WinUSB интерфейса аксессуара: идентификатор узла
/// должен совпадать с `vid`/`pid` и номером интерфейса, а цепочка портов — с
/// `ports`. При неоднозначности узел не выбирается.
fn find(vid: u16, pid: u16, ports: &[u8], interface: u8) -> Result<Vec<u16>> {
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
                break;
            }
            let Some((path, info)) = details(set, &data) else {
                continue;
            };
            let Some(id) = property(set, &info, &DEVPKEY_Device_InstanceId) else {
                continue;
            };
            if !is_node(&id, vid, pid, interface) || nodes.iter().any(|(known, _)| *known == id)
            {
                continue;
            }
            let located = property(set, &info, &DEVPKEY_Device_LocationInfo)
                .and_then(|text| port_chain(&text))
                .or_else(|| {
                    property(set, &info, &DEVPKEY_Device_LocationPaths)
                        .and_then(|text| usb_ports(&text))
                });
            if located.as_deref() != Some(ports) {
                continue;
            }
            let path = if usable(&path) { path } else { device_path(&id) };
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
    SetupDiGetDeviceInterfaceDetailW(set, data, ptr::null_mut(), 0, &mut required, ptr::null_mut());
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

/// Строковое свойство узла.
unsafe fn property(set: HDEVINFO, info: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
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
        return None;
    }
    let text: Vec<u16> = buffer.iter().copied().take_while(|unit| *unit != 0).collect();
    (!text.is_empty()).then(|| String::from_utf16_lossy(&text))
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

/// `0000.0014.0000.011.004.001.000.000.000` → `11.4.1`: группы с 4-й по 9-ю
/// без хвостовых нулей — цепочка портов от корневого концентратора.
fn port_chain(location: &str) -> Option<Vec<u8>> {
    let groups: Vec<&str> = location.split('.').collect();
    let mut ports = Vec::new();
    for group in groups.get(3..9)? {
        ports.push(group.parse::<u8>().ok()?);
    }
    while ports.last() == Some(&0) {
        ports.pop();
    }
    (!ports.is_empty()).then_some(ports)
}

/// `PCIROOT(0)#PCI(0014)#USBROOT(0)#USB(11)#USB(4)#USB(1)` → `11.4.1`.
fn usb_ports(paths: &str) -> Option<Vec<u8>> {
    let mut ports = Vec::new();
    for segment in paths.split('#').rev() {
        let Some(port) = segment
            .strip_prefix("USB(")
            .and_then(|segment| segment.strip_suffix(')'))
        else {
            break;
        };
        ports.push(port.parse::<u8>().ok()?);
    }
    ports.reverse();
    (!ports.is_empty()).then_some(ports)
}

/// Пригоден ли путь, прочитанный из набора устройств.
fn usable(path: &[u16]) -> bool {
    let text = String::from_utf16_lossy(path).to_ascii_lowercase();
    text.starts_with("\\\\?\\") && text.ends_with(WINUSB_CLASS_TEXT)
}

/// Путь интерфейса устройства: `\\?\<идентификатор узла>#<GUID класса>`.
fn device_path(id: &str) -> Vec<u16> {
    let text = format!("\\\\?\\{}#{}", id.to_ascii_lowercase().replace('\\', "#"), WINUSB_CLASS_TEXT);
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
    let event = CreateEventW(ptr::null(), 1, 0, ptr::null());
    if event.is_null() {
        let code = GetLastError();
        WinUsb_Free(usb);
        CloseHandle(file);
        return Err(failure("CreateEventW", code));
    }
    let mut handle = WinUsb {
        file,
        usb,
        event,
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
    if (alt.bInterfaceClass, alt.bInterfaceSubClass, alt.bInterfaceProtocol) != (0xff, 0xff, 0x00)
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
    for pipe in [input, output] {
        let unlimited = 0u32;
        WinUsb_SetPipePolicy(
            usb,
            pipe,
            PIPE_TRANSFER_TIMEOUT,
            size_of_val(&unlimited) as u32,
            &unlimited as *const u32 as *const c_void,
        );
        let enabled = 1u8;
        for policy in [ALLOW_PARTIAL_READS, AUTO_CLEAR_STALL] {
            WinUsb_SetPipePolicy(
                usb,
                pipe,
                policy,
                size_of_val(&enabled) as u32,
                &enabled as *const u8 as *const c_void,
            );
        }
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
    fn dotted_location_gives_the_port_chain() {
        assert_eq!(
            port_chain("0000.0014.0000.011.004.001.000.000.000"),
            Some(vec![11, 4, 1])
        );
        assert_eq!(
            port_chain("0000.0014.0000.005.000.000.000.000.000"),
            Some(vec![5])
        );
        assert_eq!(port_chain("Port_#0004.Hub_#0003"), None);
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
        assert!(is_node("USB\\VID_18D1&PID_2D00\\A1B2C3D4", 0x18d1, 0x2d00, 0));
        assert!(!is_node("USB\\VID_18D1&PID_2D00\\A1B2C3D4", 0x18d1, 0x2d00, 1));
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
