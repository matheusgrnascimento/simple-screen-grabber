//! The picture of one monitor as it changes, from Windows.Graphics.Capture:
//! the frames stay on the graphics card, and there are none while nothing
//! changes in the watched part.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{factory, Interface, Result};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO};

use crate::geometry::Rect;
use crate::win::Handle;

/// Frames that Windows may have ready: one is held until it is due.
const BUFFERS: i32 = 3;

/// An event set from the threads of Windows.
struct Signal {
    event: Handle,
    closed: AtomicBool,
}

// SAFETY: an event handle can be set from any thread.
unsafe impl Send for Signal {}
// SAFETY: as above.
unsafe impl Sync for Signal {}

impl Signal {
    fn set(&self) {
        // SAFETY: the event is owned by this value.
        unsafe {
            let _ = SetEvent(self.event.0);
        }
    }
}

/// A capture of a monitor. Ends on drop.
pub struct Screen {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// Kept for its `Closed` event.
    _item: GraphicsCaptureItem,
    size: SizeInt32,
    signal: Arc<Signal>,
    resized: Cell<bool>,
    /// The part to watch, relative to the monitor.
    area: Rect,
    /// The mouse pointer in the last frame.
    pointer: Cell<(i32, i32, isize, u32)>,
}

/// A captured frame and when Windows composed it.
pub struct Frame {
    pub texture: ID3D11Texture2D,
    pub time: i64,
    /// Gives the texture back to Windows when dropped.
    _frame: Direct3D11CaptureFrame,
}

impl Screen {
    /// Starts capturing `monitor`, with at least `interval` between frames.
    /// `area` is the part that matters, relative to the monitor.
    pub fn start(
        d3d: &ID3D11Device,
        monitor: HMONITOR,
        area: Rect,
        interval: i64,
    ) -> Result<Screen> {
        // SAFETY: creates an event owned by the wrapper.
        let event = Handle(unsafe { CreateEventW(None, false, false, None)? });
        let signal = Arc::new(Signal {
            event,
            closed: AtomicBool::new(false),
        });
        // SAFETY: COM calls on a live device and a monitor of this session.
        let (device, item) = unsafe {
            let device: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&d3d.cast::<IDXGIDevice>()?)?.cast()?;
            let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor)?;
            (device, item)
        };
        let size = item.Size()?;
        let closed = signal.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            closed.closed.store(true, Ordering::Relaxed);
            closed.set();
            Ok(())
        }))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            BUFFERS,
            size,
        )?;
        let arrived = signal.clone();
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            arrived.set();
            Ok(())
        }))?;
        let session = pool.CreateCaptureSession(&item)?;
        // Windows 11; Windows 10 draws a yellow border around the monitor.
        let _ = session.SetIsBorderRequired(false);
        // Windows 11 24H2: no more frames than needed.
        let _ = session.SetMinUpdateInterval(TimeSpan { Duration: interval });
        session.StartCapture()?;
        Ok(Screen {
            pool,
            session,
            _item: item,
            size,
            signal,
            resized: Cell::new(false),
            area,
            pointer: Cell::default(),
        })
    }

    /// The size of the monitor.
    pub fn size(&self) -> (u32, u32) {
        (self.size.Width as u32, self.size.Height as u32)
    }

    /// Signaled when there is a frame, or when the monitor is gone.
    pub fn event(&self) -> HANDLE {
        self.signal.event.0
    }

    /// The monitor was disconnected or changed its resolution.
    pub fn has_ended(&self) -> bool {
        self.resized.get() || self.signal.closed.load(Ordering::Relaxed)
    }

    /// The newest frame since the last call, if the watched part changed;
    /// older ones are dropped.
    pub fn newest(&self) -> Result<Option<Frame>> {
        let mut newest = None;
        let mut changed = false;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            changed |= self.touches_area(&frame);
            newest = Some(frame);
        }
        let Some(frame) = newest else {
            return Ok(None);
        };
        if frame.ContentSize()? != self.size {
            self.resized.set(true);
            return Ok(None);
        }
        let pointer = pointer();
        if self.pointer.replace(pointer) == pointer && !changed {
            return Ok(None);
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        Ok(Some(Frame {
            // SAFETY: the surface of a frame is a Direct3D 11 texture.
            texture: unsafe { access.GetInterface()? },
            time: frame.SystemRelativeTime()?.Duration,
            _frame: frame,
        }))
    }
}

impl Screen {
    /// Whether something changed in the watched part, as far as Windows
    /// tells (from Windows 11 24H2 on, and not for the mouse pointer).
    fn touches_area(&self, frame: &Direct3D11CaptureFrame) -> bool {
        let Ok(regions) = frame.DirtyRegions() else {
            return true;
        };
        let count = regions.Size().unwrap_or(0);
        count == 0
            || (0..count).any(|i| {
                regions.GetAt(i).map_or(true, |r| {
                    let changed = Rect::new(r.X, r.Y, r.X + r.Width, r.Y + r.Height);
                    !changed.intersect(self.area).is_empty()
                })
            })
    }
}

/// Where the mouse pointer is and how it looks.
fn pointer() -> (i32, i32, isize, u32) {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is initialized with its size.
    match unsafe { GetCursorInfo(&mut info) } {
        Ok(()) => (
            info.ptScreenPos.x,
            info.ptScreenPos.y,
            info.hCursor.0 as isize,
            info.flags.0,
        ),
        Err(_) => Default::default(),
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
