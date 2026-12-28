use std::{ffi::c_void, fmt, mem, ptr};

use windows_sys::Win32::Foundation::HWND;

use crate::canvas::Canvas;

type Hresult = i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_IDXGI_DEVICE: Guid = guid(
    0x54ec77fa,
    0x1377,
    0x44e6,
    [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c],
);

const IID_IDXGI_FACTORY2: Guid = guid(
    0x50c83a1c,
    0xe072,
    0x4c48,
    [0x87, 0xb0, 0x36, 0x30, 0xfa, 0x36, 0xa6, 0xd0],
);
const IID_ID3D11_TEXTURE2D: Guid = guid(
    0x6f15aaf2,
    0xd208,
    0x4e89,
    [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c],
);
const IID_IDCOMPOSITION_DEVICE: Guid = guid(
    0xc37ea93a,
    0xe7aa,
    0x450d,
    [0xb1, 0x6f, 0x97, 0x46, 0xcb, 0x04, 0x07, 0xf3],
);

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Guid {
    Guid {
        data1,
        data2,
        data3,
        data4,
    }
}

#[repr(C)]
struct IUnknown {
    vtable: *const IUnknownVtbl,
}

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut IUnknown, *const Guid, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut IUnknown) -> u32,
    release: unsafe extern "system" fn(*mut IUnknown) -> u32,
}

#[derive(Debug)]
struct ComError {
    operation: &'static str,
    code: Hresult,
}

impl fmt::Display for ComError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: 0x{:08X}", self.operation, self.code as u32)
    }
}

struct ComPtr(*mut IUnknown);

impl ComPtr {
    unsafe fn from_raw(pointer: *mut c_void) -> Option<Self> {
        if pointer.is_null() {
            None
        } else {
            Some(Self(pointer.cast()))
        }
    }

    unsafe fn query(&self, iid: &Guid, operation: &'static str) -> Result<Self, ComError> {
        let mut result = ptr::null_mut();
        let code = ((*self.0).vtable.as_ref().unwrap().query_interface)(self.0, iid, &mut result);
        check(code, operation)?;
        Self::from_raw(result).ok_or(ComError { operation, code })
    }

    unsafe fn call<T>(&self, index: usize, arguments: impl FnOnce(*const c_void) -> T) -> T {
        let entry = *((*self.0).vtable.cast::<*const c_void>()).add(index);
        arguments(entry)
    }

    unsafe fn result(
        &self,
        index: usize,
        operation: &'static str,
        function: impl FnOnce(*const c_void) -> Hresult,
    ) -> Result<(), ComError> {
        let entry = *((*self.0).vtable.cast::<*const c_void>()).add(index);
        check(function(entry), operation)
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        unsafe { ((*self.0).vtable.as_ref().unwrap().release)(self.0) };
    }
}

fn check(code: Hresult, operation: &'static str) -> Result<(), ComError> {
    if code < 0 {
        Err(ComError { operation, code })
    } else {
        Ok(())
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SwapChainDesc1 {
    width: u32,
    height: u32,
    format: u32,
    stereo: i32,
    sample_count: u32,
    sample_quality: u32,
    buffer_usage: u32,
    buffer_count: u32,
    scaling: u32,
    swap_effect: u32,
    alpha_mode: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Texture2DDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    bind_flags: u32,
    cpu_access_flags: u32,
    misc_flags: u32,
}

#[repr(C)]
struct MappedSubresource {
    data: *mut c_void,
    row_pitch: u32,
    depth_pitch: u32,
}

pub struct CompositionRenderer {
    // Destruction order matters: release the context before the device.
    device: ComPtr,
    context: ComPtr,
    swap_chain: ComPtr,
    composition_device: ComPtr,
    // Kept alive until teardown: the composition tree owns the displayed content.
    _target: ComPtr,
    _visual: ComPtr,
    staging: Option<ComPtr>,
    #[cfg(debug_assertions)]
    verify_next: bool,
    width: u32,
    height: u32,
}

impl CompositionRenderer {
    pub fn new(hwnd: HWND) -> Result<Self, String> {
        unsafe { Self::create(hwnd).map_err(|error| error.to_string()) }
    }

    unsafe fn create(hwnd: HWND) -> Result<Self, ComError> {
        let mut device = ptr::null_mut();
        let mut context = ptr::null_mut();
        check(
            D3D11CreateDevice(
                ptr::null_mut(),
                1,
                ptr::null_mut(),
                0x20,
                ptr::null(),
                0,
                7,
                &mut device,
                ptr::null_mut(),
                &mut context,
            ),
            "D3D11CreateDevice",
        )?;
        let device = ComPtr::from_raw(device).ok_or(ComError {
            operation: "D3D11CreateDevice",
            code: -1,
        })?;
        let context = ComPtr::from_raw(context).ok_or(ComError {
            operation: "D3D11CreateDevice",
            code: -1,
        })?;
        let dxgi_device = device.query(
            &IID_IDXGI_DEVICE,
            "ID3D11Device::QueryInterface(IDXGIDevice)",
        )?;
        #[cfg(debug_assertions)]
        eprintln!("dcomp: device acquired");
        let adapter = query_adapter(&dxgi_device, "IDXGIDevice::GetAdapter")?;
        let factory = query_parent(&adapter, &IID_IDXGI_FACTORY2, 6, "IDXGIAdapter::GetParent")?;

        let (swap_chain, composition_device, target, visual) =
            create_surface(&device, &dxgi_device, &factory, hwnd, 1, 1)?;
        #[cfg(debug_assertions)]
        eprintln!("dcomp: surface acquired");
        let renderer = Self {
            context,
            device,
            swap_chain,
            composition_device,
            _target: target,
            _visual: visual,
            staging: None,
            #[cfg(debug_assertions)]
            verify_next: false,
            width: 1,
            height: 1,
        };
        Ok(renderer)
    }

    unsafe fn resize(&mut self, width: i32, height: i32) -> Result<(), ComError> {
        if (width as u32 == self.width && height as u32 == self.height)
            || width <= 0
            || height <= 0
            || width > 16384
            || height > 16384
        {
            return Ok(());
        }
        // Resize the existing composition swap chain instead of creating a second
        // target for the same HWND (the latter returns DXGI_ERROR_INVALID_CALL).
        self.staging = None;
        self.swap_chain
            .result(13, "IDXGISwapChain::ResizeBuffers", |entry| {
                let function: unsafe extern "system" fn(
                    *mut IUnknown,
                    u32,
                    u32,
                    u32,
                    u32,
                    u32,
                ) -> Hresult = mem::transmute(entry);
                function(self.swap_chain.0, 2, width as u32, height as u32, 87, 0)
            })?;
        self.width = width as u32;
        self.height = height as u32;
        Ok(())
    }

    pub fn present(&mut self, _hwnd: HWND, canvas: &Canvas) -> Result<(), String> {
        unsafe {
            if canvas.width as u32 != self.width || canvas.height as u32 != self.height {
                self.resize(canvas.width, canvas.height)
                    .map_err(|error| error.to_string())?;
            }
            self.upload(canvas).map_err(|error| error.to_string())
        }
    }

    unsafe fn upload(&mut self, canvas: &Canvas) -> Result<(), ComError> {
        if self.staging.is_none() {
            let description = Texture2DDesc {
                width: self.width,
                height: self.height,
                mip_levels: 1,
                array_size: 1,
                format: 87,
                sample_count: 1,
                sample_quality: 0,
                usage: 3,
                bind_flags: 0,
                cpu_access_flags: 0x10000,
                misc_flags: 0,
            };
            let mut texture = ptr::null_mut();
            self.device
                .result(5, "ID3D11Device::CreateTexture2D", |entry| {
                    let function: unsafe extern "system" fn(
                        *mut IUnknown,
                        *const Texture2DDesc,
                        *const c_void,
                        *mut *mut c_void,
                    ) -> Hresult = mem::transmute(entry);
                    function(self.device.0, &description, ptr::null(), &mut texture)
                })?;
            let texture = ComPtr::from_raw(texture).ok_or(ComError {
                operation: "ID3D11Device::CreateTexture2D(null texture)",
                code: -1,
            })?;
            #[cfg(debug_assertions)]
            let _ = &description;
            self.staging = Some(texture);
        }
        let staging = self.staging.as_ref().unwrap();
        let mut mapped = MappedSubresource {
            data: ptr::null_mut(),
            row_pitch: 0,
            depth_pitch: 0,
        };
        self.context
            .result(14, "ID3D11DeviceContext::Map", |entry| {
                let function: unsafe extern "system" fn(
                    *mut IUnknown,
                    *mut IUnknown,
                    u32,
                    u32,
                    u32,
                    *mut MappedSubresource,
                ) -> Hresult = mem::transmute(entry);
                function(self.context.0, staging.0, 0, 2, 0, &mut mapped)
            })?;
        let row_bytes = self.width as usize * 4;
        if mapped.data.is_null() || (mapped.row_pitch as usize) < row_bytes {
            self.context.call(15, |entry| {
                let function: unsafe extern "system" fn(*mut IUnknown, *mut IUnknown, u32) =
                    mem::transmute(entry);
                function(self.context.0, staging.0, 0);
            });
            return Err(ComError {
                operation: "ID3D11DeviceContext::Map(invalid pitch)",
                code: -1,
            });
        }
        for row in 0..self.height as usize {
            ptr::copy_nonoverlapping(
                canvas
                    .pixels()
                    .as_ptr()
                    .add(row * self.width as usize)
                    .cast::<u8>(),
                mapped
                    .data
                    .cast::<u8>()
                    .add(row * mapped.row_pitch as usize),
                row_bytes,
            );
        }
        self.context.call(15, |entry| {
            let function: unsafe extern "system" fn(*mut IUnknown, *mut IUnknown, u32) =
                mem::transmute(entry);
            function(self.context.0, staging.0, 0);
        });

        let mut buffer = ptr::null_mut();
        self.swap_chain
            .result(9, "IDXGISwapChain::GetBuffer", |entry| {
                let function: unsafe extern "system" fn(
                    *mut IUnknown,
                    u32,
                    *const Guid,
                    *mut *mut c_void,
                ) -> Hresult = mem::transmute(entry);
                function(self.swap_chain.0, 0, &IID_ID3D11_TEXTURE2D, &mut buffer)
            })?;
        let buffer = ComPtr::from_raw(buffer).ok_or(ComError {
            operation: "IDXGISwapChain::GetBuffer(null buffer)",
            code: -1,
        })?;
        self.copy_texture(&buffer, staging);
        #[cfg(debug_assertions)]
        if self.verify_next {
            self.verify_next = false;
            self.verify_texture(&buffer, canvas)?;
        }
        drop(buffer);
        self.swap_chain
            .result(8, "IDXGISwapChain::Present", |entry| {
                let function: unsafe extern "system" fn(*mut IUnknown, u32, u32) -> Hresult =
                    mem::transmute(entry);
                function(self.swap_chain.0, 0, 0)
            })?;
        self.composition_device
            .result(3, "IDCompositionDevice::Commit", |entry| {
                let function: unsafe extern "system" fn(*mut IUnknown) -> Hresult =
                    mem::transmute(entry);
                function(self.composition_device.0)
            })?;
        self.composition_device
            .result(4, "IDCompositionDevice::WaitForCommitCompletion", |entry| {
                let function: unsafe extern "system" fn(*mut IUnknown) -> Hresult =
                    mem::transmute(entry);
                function(self.composition_device.0)
            })
    }
    unsafe fn copy_texture(&self, destination: &ComPtr, source: &ComPtr) {
        // ID3D11DeviceContext has seven methods before its shader-state methods.
        self.context.call(47, |entry| {
            let function: unsafe extern "system" fn(*mut IUnknown, *mut IUnknown, *mut IUnknown) =
                mem::transmute(entry);
            function(self.context.0, destination.0, source.0);
        });
    }

    #[cfg(debug_assertions)]
    pub fn verify_next_frame(&mut self) {
        self.verify_next = true;
    }

    #[cfg(debug_assertions)]
    unsafe fn verify_texture(&self, source: &ComPtr, canvas: &Canvas) -> Result<(), ComError> {
        let mut readback = ptr::null_mut();
        let description = Texture2DDesc {
            width: self.width,
            height: self.height,
            mip_levels: 1,
            array_size: 1,
            format: 87,
            sample_count: 1,
            sample_quality: 0,
            usage: 3,
            bind_flags: 0,
            cpu_access_flags: 0x20000,
            misc_flags: 0,
        };
        self.device
            .result(5, "ID3D11Device::CreateTexture2D(readback)", |entry| {
                let function: unsafe extern "system" fn(
                    *mut IUnknown,
                    *const Texture2DDesc,
                    *const c_void,
                    *mut *mut c_void,
                ) -> Hresult = mem::transmute(entry);
                function(self.device.0, &description, ptr::null(), &mut readback)
            })?;
        let readback = ComPtr::from_raw(readback).ok_or(ComError {
            operation: "ID3D11Device::CreateTexture2D(readback null)",
            code: -1,
        })?;
        self.copy_texture(&readback, source);
        let mut mapped = MappedSubresource {
            data: ptr::null_mut(),
            row_pitch: 0,
            depth_pitch: 0,
        };
        // Map(READ) waits for the queued copy on the immediate context.
        let map_result = self
            .context
            .result(14, "ID3D11DeviceContext::Map(readback)", |entry| {
                let function: unsafe extern "system" fn(
                    *mut IUnknown,
                    *mut IUnknown,
                    u32,
                    u32,
                    u32,
                    *mut MappedSubresource,
                ) -> Hresult = mem::transmute(entry);
                function(self.context.0, readback.0, 0, 1, 0, &mut mapped)
            })
            .and_then(|()| {
                let row_bytes = self.width as usize * 4;
                if mapped.data.is_null() || (mapped.row_pitch as usize) < row_bytes {
                    return Err(ComError {
                        operation: "ID3D11DeviceContext::Map(readback pitch)",
                        code: -1,
                    });
                }
                for row in 0..self.height as usize {
                    let source = canvas
                        .pixels()
                        .as_ptr()
                        .add(row * self.width as usize)
                        .cast::<u8>();
                    let actual = mapped
                        .data
                        .cast::<u8>()
                        .add(row * mapped.row_pitch as usize);
                    if std::slice::from_raw_parts(source, row_bytes)
                        != std::slice::from_raw_parts(actual, row_bytes)
                    {
                        return Err(ComError {
                            operation: "DirectComposition upload mismatch",
                            code: -1,
                        });
                    }
                }
                Ok(())
            });
        self.context.call(15, |entry| {
            let function: unsafe extern "system" fn(*mut IUnknown, *mut IUnknown, u32) =
                mem::transmute(entry);
            function(self.context.0, readback.0, 0);
        });
        map_result
    }
}

unsafe fn query_adapter(device: &ComPtr, operation: &'static str) -> Result<ComPtr, ComError> {
    let mut result = ptr::null_mut();
    device.result(7, operation, |entry| {
        let function: unsafe extern "system" fn(*mut IUnknown, *mut *mut c_void) -> Hresult =
            mem::transmute(entry);
        function(device.0, &mut result)
    })?;
    ComPtr::from_raw(result).ok_or(ComError {
        operation,
        code: -1,
    })
}

unsafe fn query_parent(
    object: &ComPtr,
    iid: &Guid,
    index: usize,
    operation: &'static str,
) -> Result<ComPtr, ComError> {
    let mut result = ptr::null_mut();
    object.result(index, operation, |entry| {
        let function: unsafe extern "system" fn(
            *mut IUnknown,
            *const Guid,
            *mut *mut c_void,
        ) -> Hresult = mem::transmute(entry);
        function(object.0, iid, &mut result)
    })?;
    ComPtr::from_raw(result).ok_or(ComError {
        operation,
        code: -1,
    })
}

unsafe fn create_surface(
    device: &ComPtr,
    dxgi_device: &ComPtr,
    factory: &ComPtr,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> Result<(ComPtr, ComPtr, ComPtr, ComPtr), ComError> {
    let description = SwapChainDesc1 {
        width,
        height,
        format: 87,
        stereo: 0,
        sample_count: 1,
        sample_quality: 0,
        buffer_usage: 0x20,
        buffer_count: 2,
        scaling: 0,
        swap_effect: 4,
        alpha_mode: 1,
        flags: 0,
    };
    let mut swap_chain = ptr::null_mut();
    factory.result(
        24,
        "IDXGIFactory2::CreateSwapChainForComposition",
        |entry| {
            let function: unsafe extern "system" fn(
                *mut IUnknown,
                *mut IUnknown,
                *const SwapChainDesc1,
                *mut c_void,
                *mut *mut c_void,
            ) -> Hresult = mem::transmute(entry);
            function(
                factory.0,
                device.0,
                &description,
                ptr::null_mut(),
                &mut swap_chain,
            )
        },
    )?;
    let swap_chain = ComPtr::from_raw(swap_chain).ok_or(ComError {
        operation: "IDXGIFactory2::CreateSwapChainForComposition(null swap chain)",
        code: -1,
    })?;

    let mut composition_device = ptr::null_mut();
    check(
        DCompositionCreateDevice(
            dxgi_device.0,
            &IID_IDCOMPOSITION_DEVICE,
            &mut composition_device,
        ),
        "DCompositionCreateDevice",
    )?;
    let composition_device = ComPtr::from_raw(composition_device).ok_or(ComError {
        operation: "DCompositionCreateDevice(null device)",
        code: -1,
    })?;
    let target = create_composition_object(
        &composition_device,
        6,
        "IDCompositionDevice::CreateTargetForHwnd",
        |entry, output| {
            let function: unsafe extern "system" fn(
                *mut IUnknown,
                HWND,
                i32,
                *mut *mut c_void,
            ) -> Hresult = mem::transmute(entry);
            function(composition_device.0, hwnd, 1, output)
        },
    )?;
    let visual = create_composition_object(
        &composition_device,
        7,
        "IDCompositionDevice::CreateVisual",
        |entry, output| {
            let function: unsafe extern "system" fn(*mut IUnknown, *mut *mut c_void) -> Hresult =
                mem::transmute(entry);
            function(composition_device.0, output)
        },
    )?;
    visual.result(15, "IDCompositionVisual::SetContent", |entry| {
        let function: unsafe extern "system" fn(*mut IUnknown, *mut IUnknown) -> Hresult =
            mem::transmute(entry);
        function(visual.0, swap_chain.0)
    })?;
    target.result(3, "IDCompositionTarget::SetRoot", |entry| {
        let function: unsafe extern "system" fn(*mut IUnknown, *mut IUnknown) -> Hresult =
            mem::transmute(entry);
        function(target.0, visual.0)
    })?;
    composition_device.result(3, "IDCompositionDevice::Commit", |entry| {
        let function: unsafe extern "system" fn(*mut IUnknown) -> Hresult = mem::transmute(entry);
        function(composition_device.0)
    })?;
    Ok((swap_chain, composition_device, target, visual))
}

unsafe fn create_composition_object(
    device: &ComPtr,
    index: usize,
    operation: &'static str,
    function: impl FnOnce(*const c_void, *mut *mut c_void) -> Hresult,
) -> Result<ComPtr, ComError> {
    let mut result = ptr::null_mut();
    device.result(index, operation, |entry| function(entry, &mut result))?;
    ComPtr::from_raw(result).ok_or(ComError {
        operation,
        code: -1,
    })
}

#[link(name = "d3d11")]
#[link(name = "dcomp")]
extern "system" {
    fn D3D11CreateDevice(
        adapter: *mut c_void,
        driver_type: u32,
        software: *mut c_void,
        flags: u32,
        feature_levels: *const u32,
        feature_level_count: u32,
        sdk_version: u32,
        device: *mut *mut c_void,
        feature_level: *mut u32,
        context: *mut *mut c_void,
    ) -> Hresult;
    fn DCompositionCreateDevice(
        device: *mut IUnknown,
        iid: *const Guid,
        composition_device: *mut *mut c_void,
    ) -> Hresult;
}
