//! The video file: H.264 and AAC in an MP4, encoded with Media Foundation.
//! Frames go from the screen to the encoder without leaving the graphics
//! card, when it has one.
//!
//! The file is written in fragments, so what was recorded can be played
//! even if the app or the computer stops before the end.

use std::path::Path;

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, D3D11_BIND_RENDER_TARGET,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_RATIONAL,
};
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_Quality, eAVEncH264VProfile_High, CODECAPI_AVEncCommonQuality,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode,
    IMF2DBuffer, IMFActivate, IMFAttributes, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType,
    IMFSample, IMFSinkWriter, IMFVideoSampleAllocatorEx, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateSinkWriterFromURL, MFCreateVideoSampleAllocatorEx, MFMediaType_Audio,
    MFMediaType_Video, MFNominalRange_16_235, MFTEnumEx, MFTranscodeContainerType_FMPEG4,
    MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE, MFT_REGISTER_TYPE_INFO,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE,
    MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SA_D3D11_BINDFLAGS, MF_SINK_WRITER_D3D_MANAGER, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_TRANSCODE_CONTAINERTYPE,
};
use windows::Win32::System::Com::CoTaskMemFree;

use super::sound::{CHANNELS, FRAME_BYTES};
use super::timeline::{duration, SAMPLE_RATE};
use crate::geometry::Rect;
use crate::log;

/// Encoding quality, from 1 to 100. Text measured the same here as at 95
/// and as without compression: what is left is the color resolution of the
/// format, one color for every 2x2 pixels.
const QUALITY: u32 = 85;
/// Only a hint: the quality decides.
const BITRATE: u32 = 40_000_000;
/// A full frame at least this often, to jump to while playing.
const KEYFRAME_SECONDS: u32 = 2;
/// The largest side of an H.264 frame that hardware encodes.
const H264_MAX_SIDE: i32 = 4096;
/// Graphics cards refuse smaller frames, some only after the first one. The
/// encoder of Windows takes them, and so few pixels cost it little.
const HARDWARE_MIN: (u32, u32) = (160, 128);
/// AAC at 192 kbit/s, the most that the encoder of Windows gives.
const SOUND_BYTES_PER_SECOND: u32 = 24_000;
/// Frames on their way to the encoder. When it falls behind, frames are
/// dropped instead of piling up in memory.
const BUFFERS: u32 = 8;

/// The frames per second to aim for on this computer: without an encoder in
/// the graphics card, the processor encodes, and 60 would keep it busy.
pub fn wanted_frames_per_second() -> u32 {
    if has_hardware_encoder() {
        60
    } else {
        30
    }
}

fn has_hardware_encoder() -> bool {
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: on success `list` holds `count` references, taken out one by
    // one here, in memory to free with CoTaskMemFree.
    unsafe {
        let found = MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE,
            None,
            Some(&output),
            &mut list,
            &mut count,
        );
        if found.is_err() || list.is_null() {
            return false;
        }
        for i in 0..count as usize {
            drop((*list.add(i)).take());
        }
        CoTaskMemFree(Some(list.cast_const().cast()));
    }
    count > 0
}

fn attributes(size: u32) -> Result<IMFAttributes> {
    let mut attributes = None;
    // SAFETY: the result is written to `attributes`.
    unsafe { MFCreateAttributes(&mut attributes, size)? };
    attributes.ok_or_else(|| E_FAIL.into())
}

/// Two values in one attribute, as Media Foundation packs sizes and ratios.
fn pair(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

fn video_type(
    format: &windows::core::GUID,
    (width, height): (u32, u32),
    frames_per_second: u32,
) -> Result<IMFMediaType> {
    // SAFETY: plain setters on a new object.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(frames_per_second, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        for (key, value) in [
            (&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0),
            (&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
            (&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
            (&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
            (&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
        ] {
            t.SetUINT32(key, value as u32)?;
        }
        Ok(t)
    }
}

fn sound_type(format: &windows::core::GUID, bytes_per_second: u32) -> Result<IMFMediaType> {
    // SAFETY: plain setters on a new object.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
        Ok(t)
    }
}

/// The part of the screen to record, for the converter and the encoder.
#[derive(Clone, Copy)]
pub struct Source {
    /// The size of the captured monitor.
    pub monitor: (u32, u32),
    /// The recorded part, relative to the monitor.
    pub area: Rect,
    pub frames_per_second: u32,
}

impl Source {
    fn size(&self) -> (u32, u32) {
        (self.area.width() as u32, self.area.height() as u32)
    }
}

/// A video file being written.
pub struct Encoder {
    writer: IMFSinkWriter,
    video: u32,
    sound: u32,
    samples: IMFVideoSampleAllocatorEx,
    converter: Converter,
    context: ID3D11DeviceContext,
    /// The newest frame and where it goes. It is written once the next one
    /// tells how long it shows: a fragment of the file only knows its
    /// frames by their durations, and a wrong one would move the rest of
    /// the video away from the sound.
    newest: Option<(IMFSample, i64)>,
}

impl Encoder {
    /// Creates the file and prepares the encoder: the one of the graphics
    /// card, or the one of Windows if that refuses the size.
    pub fn create(
        file: &Path,
        d3d: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source: Source,
    ) -> Result<Encoder> {
        let (mut token, mut manager) = (0, None);
        // SAFETY: the results are written to the locals; the device is live.
        let manager: IMFDXGIDeviceManager = unsafe {
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(d3d, token)?;
            manager
        };
        let input = video_type(&MFVideoFormat_NV12, source.size(), source.frames_per_second)?;
        let (width, height) = source.size();
        let large = width >= HARDWARE_MIN.0 && height >= HARDWARE_MIN.1;
        let (writer, video, sound) = match open_writer(file, &manager, &input, source, large) {
            Err(err) if large => {
                log!("graphics card encoder not used: {err}");
                open_writer(file, &manager, &input, source, false)?
            }
            writer => writer?,
        };
        // SAFETY: COM calls on objects created here; the allocator is
        // written to `raw`, which owns one reference.
        let samples = unsafe {
            let mut raw = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw)?;
            let samples = IMFVideoSampleAllocatorEx::from_raw(raw);
            samples.SetDirectXManager(&manager)?;
            let options = attributes(1)?;
            options.SetUINT32(&MF_SA_D3D11_BINDFLAGS, D3D11_BIND_RENDER_TARGET.0 as u32)?;
            samples.InitializeSampleAllocatorEx(2, BUFFERS, &options, &input)?;
            samples
        };
        Ok(Encoder {
            writer,
            video,
            sound,
            samples,
            converter: Converter::new(d3d, context, source)?,
            context: context.clone(),
            newest: None,
        })
    }

    /// Shows a frame of the monitor from `at` on. `false` when the encoder
    /// is behind and the frame was dropped.
    pub fn frame(&mut self, monitor: &ID3D11Texture2D, at: i64) -> Result<bool> {
        let Some((sample, texture)) = self.next_sample()? else {
            return Ok(false);
        };
        self.converter.convert(monitor, &texture)?;
        self.write_newest(at)?;
        self.newest = Some((sample, at));
        Ok(true)
    }

    /// Shows the newest frame again from `at` on: the screen did not change.
    pub fn repeat(&mut self, at: i64) -> Result<()> {
        let Some((newest, _)) = &self.newest else {
            return Ok(());
        };
        let newest = texture_of(newest)?;
        if let Some((sample, texture)) = self.next_sample()? {
            // SAFETY: both textures have the size and format of the frames.
            unsafe { self.context.CopyResource(&texture, &newest) };
            self.write_newest(at)?;
            self.newest = Some((sample, at));
        }
        Ok(())
    }

    fn next_sample(&self) -> Result<Option<(IMFSample, ID3D11Texture2D)>> {
        // SAFETY: takes a sample that the encoder is done with.
        let Ok(sample) = (unsafe { self.samples.AllocateSample() }) else {
            return Ok(None);
        };
        // SAFETY: the buffer is a texture; its length must be set by hand.
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
        }
        let texture = texture_of(&sample)?;
        Ok(Some((sample, texture)))
    }

    /// Writes the newest frame, which shows until `end`.
    fn write_newest(&mut self, end: i64) -> Result<()> {
        let Some((sample, at)) = self.newest.take() else {
            return Ok(());
        };
        // SAFETY: plain calls on objects owned here.
        unsafe {
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration((end - at).max(1))?;
            self.writer.WriteSample(self.video, &sample)
        }
    }

    /// Writes sound at `at`.
    pub fn sound(&self, bytes: &[u8], at: i64) -> Result<()> {
        self.write_sound(bytes.len(), at, |buffer| buffer.copy_from_slice(bytes))
    }

    /// Writes `frames` of silence at `at`.
    pub fn silence(&self, frames: i64, at: i64) -> Result<()> {
        // At most a second in one buffer.
        let (mut left, mut at) = (frames, at);
        while left > 0 {
            let now = left.min(SAMPLE_RATE);
            self.write_sound(now as usize * FRAME_BYTES, at, |buffer| buffer.fill(0))?;
            left -= now;
            at += duration(now);
        }
        Ok(())
    }

    fn write_sound(&self, length: usize, at: i64, fill: impl FnOnce(&mut [u8])) -> Result<()> {
        if length == 0 {
            return Ok(());
        }
        // SAFETY: the locked memory holds `length` bytes until Unlock.
        unsafe {
            let buffer = MFCreateMemoryBuffer(length as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            fill(std::slice::from_raw_parts_mut(data, length));
            buffer.Unlock()?;
            buffer.SetCurrentLength(length as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(duration((length / FRAME_BYTES) as i64))?;
            self.writer.WriteSample(self.sound, &sample)
        }
    }

    /// Writes what is left of a video that ends at `end`, and closes the
    /// file.
    pub fn finish(mut self, end: i64) -> Result<()> {
        let written = self.write_newest(end);
        // SAFETY: the last call on the writer.
        unsafe { self.writer.Finalize() }.and(written)
    }
}

/// The writer with its video and sound streams, ready for input.
fn open_writer(
    file: &Path,
    manager: &IMFDXGIDeviceManager,
    input: &IMFMediaType,
    source: Source,
    hardware: bool,
) -> Result<(IMFSinkWriter, u32, u32)> {
    let large = source.area.width().max(source.area.height()) > H264_MAX_SIDE;
    let format = if large {
        &MFVideoFormat_HEVC
    } else {
        &MFVideoFormat_H264
    };
    // SAFETY: COM calls on objects created here; the path is copied.
    unsafe {
        let options = attributes(4)?;
        options.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, manager)?;
        options.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware.into())?;
        // The limited number of frame buffers holds it back instead.
        options.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        options.SetGUID(
            &MF_TRANSCODE_CONTAINERTYPE,
            &MFTranscodeContainerType_FMPEG4,
        )?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(file), None, &options)?;

        let output = video_type(format, source.size(), source.frames_per_second)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
        if !large {
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        let video = writer.AddStream(&output)?;
        let encoding = attributes(4)?;
        encoding.SetUINT32(
            &CODECAPI_AVEncCommonRateControlMode,
            eAVEncCommonRateControlMode_Quality.0 as u32,
        )?;
        encoding.SetUINT32(&CODECAPI_AVEncCommonQuality, QUALITY)?;
        encoding.SetUINT32(
            &CODECAPI_AVEncMPVGOPSize,
            source.frames_per_second * KEYFRAME_SECONDS,
        )?;
        if !hardware {
            // The encoder of Windows would collect frames to compress them
            // better: 720 MB at 1920x1080, instead of 240.
            encoding.SetUINT32(&CODECAPI_AVLowLatencyMode, 1)?;
        }
        writer.SetInputMediaType(video, input, &encoding)?;

        let sound = writer.AddStream(&sound_type(&MFAudioFormat_AAC, SOUND_BYTES_PER_SECOND)?)?;
        let pcm = sound_type(&MFAudioFormat_PCM, SAMPLE_RATE as u32 * FRAME_BYTES as u32)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, FRAME_BYTES as u32)?;
        writer.SetInputMediaType(sound, &pcm, None)?;
        writer.BeginWriting()?;
        Ok((writer, video, sound))
    }
}

/// The texture of a sample from the allocator.
fn texture_of(sample: &IMFSample) -> Result<ID3D11Texture2D> {
    // SAFETY: the first buffer of these samples is a Direct3D 11 texture;
    // `raw` owns one reference to it.
    unsafe {
        let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
        let mut raw = std::ptr::null_mut();
        buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
        Ok(ID3D11Texture2D::from_raw(raw))
    }
}

/// Cuts the recorded part out of the screen and converts it to the colors
/// of video (BT.709), without scaling, on the graphics card.
struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    formats: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Converter {
    fn new(d3d: &ID3D11Device, context: &ID3D11DeviceContext, source: Source) -> Result<Converter> {
        let rate = DXGI_RATIONAL {
            Numerator: source.frames_per_second,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: source.monitor.0,
            InputHeight: source.monitor.1,
            OutputFrameRate: rate,
            OutputWidth: source.size().0,
            OutputHeight: source.size().1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
        };
        let area = RECT {
            left: source.area.left,
            top: source.area.top,
            right: source.area.right,
            bottom: source.area.bottom,
        };
        // SAFETY: COM calls on a live device and objects created here.
        unsafe {
            let device: ID3D11VideoDevice = d3d.cast()?;
            let context: ID3D11VideoContext1 = context.cast()?;
            let formats = device.CreateVideoProcessorEnumerator(&content)?;
            let processor = device.CreateVideoProcessor(&formats, 0)?;
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&area));
            // No "enhancements" by the driver: the colors as on screen.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            Ok(Converter {
                device,
                context,
                formats,
                processor,
            })
        }
    }

    fn convert(&self, monitor: &ID3D11Texture2D, frame: &ID3D11Texture2D) -> Result<()> {
        let input = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let output = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let (mut from, mut to) = (None, None);
        // SAFETY: the views are written to the locals and used while the
        // textures are alive; the reference in `stream` is dropped here.
        unsafe {
            self.device.CreateVideoProcessorInputView(
                monitor,
                &self.formats,
                &input,
                Some(&mut from),
            )?;
            self.device.CreateVideoProcessorOutputView(
                frame,
                &self.formats,
                &output,
                Some(&mut to),
            )?;
            let to = to.ok_or(E_FAIL)?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(from),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                &to,
                0,
                std::slice::from_ref(&stream),
            );
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }
}
