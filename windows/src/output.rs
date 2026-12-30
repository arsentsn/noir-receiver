//! The output device, as the player's feeding thread sees it: somewhere to write frames, how many
//! it still holds, and a wait for it to want more. WASAPI on Windows; elsewhere a clock that eats
//! audio at the right speed, which is what lets `protocol-test.py` run on a Mac or Linux.
//!
//! One thread opens, uses and drops a `Device`.

#[cfg(windows)]
pub use wasapi::Device;

#[cfg(not(windows))]
pub use silent::Device;

/// How much the device is asked to hold. Kept short, since it is what plays on after a pause is
/// asked for and before a volume change is heard.
const BUFFER_MS: u32 = 40;

#[cfg(windows)]
mod wasapi {
    use std::time::{Duration, Instant};

    use windows::core::{Result, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
    use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    use crate::protocol::WavFormat;

    /// How often the default device is asked for again. It is a cheap call, and one second is
    /// quick enough for someone who has just switched outputs.
    const DEFAULT_CHECK: Duration = Duration::from_secs(1);

    pub struct Device {
        // Released before COM is, so in this order.
        render: IAudioRenderClient,
        client: IAudioClient,
        endpoints: IMMDeviceEnumerator,
        id: String,
        event: Event,
        checked: Instant,
        capacity: usize,
        channels: usize,
        running: bool,
        _com: Com,
    }

    struct Event(HANDLE);
    impl Drop for Event {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    struct Com;
    impl Com {
        fn new() -> Result<Self> {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
            Ok(Com)
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }

    unsafe fn default_endpoint(endpoints: &IMMDeviceEnumerator) -> Result<(IMMDevice, String)> {
        let device = endpoints.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id: PWSTR = device.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok((device, text))
    }

    impl Device {
        /// The system default output, always: Windows' own Sound setting decides where the stream
        /// plays, as it does for every other app.
        pub fn open(format: WavFormat) -> Result<Self> {
            let com = Com::new()?;
            unsafe {
                let endpoints: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let (device, id) = default_endpoint(&endpoints)?;
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

                let block = format.channels * 4;
                let wave = WAVEFORMATEXTENSIBLE {
                    Format: WAVEFORMATEX {
                        wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                        nChannels: format.channels,
                        nSamplesPerSec: format.rate,
                        nAvgBytesPerSec: format.rate * block as u32,
                        nBlockAlign: block,
                        wBitsPerSample: 32,
                        cbSize: 22,
                    },
                    Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
                    dwChannelMask: speakers(format.channels),
                    SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
                };
                // AUTOCONVERTPCM: Windows resamples and remixes to whatever the device runs at.
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    super::BUFFER_MS as i64 * 10_000,
                    0,
                    &wave as *const _ as *const WAVEFORMATEX,
                    None,
                )?;
                let event = Event(CreateEventW(None, false, false, None)?);
                client.SetEventHandle(event.0)?;
                Ok(Device {
                    render: client.GetService()?,
                    capacity: client.GetBufferSize()? as usize,
                    client,
                    endpoints,
                    id,
                    event,
                    checked: Instant::now(),
                    channels: format.channels as usize,
                    running: false,
                    _com: com,
                })
            }
        }

        /// Frames the device can hold.
        pub fn capacity(&self) -> usize {
            self.capacity
        }

        /// Frames written and not yet played.
        pub fn queued(&self) -> Result<usize> {
            unsafe { Ok(self.client.GetCurrentPadding()? as usize) }
        }

        pub fn write(&mut self, samples: &[f32]) -> Result<()> {
            let frames = (samples.len() / self.channels) as u32;
            unsafe {
                let to = self.render.GetBuffer(frames)? as *mut f32;
                std::ptr::copy_nonoverlapping(samples.as_ptr(), to, samples.len());
                self.render.ReleaseBuffer(frames, 0)
            }
        }

        /// Plays, and returns once the device wants more. An error is a device that is gone, or
        /// that is no longer the default: either way the answer is to open another.
        pub fn wait(&mut self) -> Result<()> {
            unsafe {
                if !self.running {
                    self.client.Start()?;
                    self.running = true;
                }
                WaitForSingleObject(self.event.0, 100);
                if self.checked.elapsed() >= DEFAULT_CHECK {
                    self.checked = Instant::now();
                    if default_endpoint(&self.endpoints)?.1 != self.id {
                        return Err(windows::core::Error::new(
                            AUDCLNT_E_DEVICE_INVALIDATED,
                            "another output is now the default",
                        ));
                    }
                }
            }
            Ok(())
        }

        /// Stops where it is, keeping what it holds.
        pub fn pause(&mut self) {
            if self.running {
                unsafe {
                    let _ = self.client.Stop();
                }
                self.running = false;
            }
        }

        /// Stops and drops what it holds.
        pub fn discard(&mut self) {
            self.pause();
            unsafe {
                let _ = self.client.Reset();
            }
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            self.pause();
        }
    }

    /// Which speakers `channels` channels mean, in WAV order.
    fn speakers(channels: u16) -> u32 {
        match channels {
            1 => 0x4,
            2 => 0x3,
            4 => 0x33,
            6 => 0x3F,
            8 => 0x63F,
            n => (1 << n) - 1,
        }
    }
}

#[cfg(not(windows))]
mod silent {
    use std::time::{Duration, Instant};

    use crate::protocol::WavFormat;

    pub struct Device {
        rate: f64,
        channels: usize,
        held: f64,
        since: Option<Instant>,
    }

    impl Device {
        pub fn open(format: WavFormat) -> Result<Self, String> {
            let (rate, channels) = (format.rate as f64, format.channels as usize);
            Ok(Device { rate, channels, held: 0.0, since: None })
        }

        pub fn capacity(&self) -> usize {
            (self.rate * super::BUFFER_MS as f64 / 1000.0) as usize
        }

        pub fn queued(&self) -> Result<usize, String> {
            let played = self.since.map_or(0.0, |t| t.elapsed().as_secs_f64() * self.rate);
            Ok((self.held - played).max(0.0) as usize)
        }

        pub fn write(&mut self, samples: &[f32]) -> Result<(), String> {
            self.held = self.queued()? as f64 + (samples.len() / self.channels) as f64;
            self.since = self.since.map(|_| Instant::now());
            Ok(())
        }

        pub fn wait(&mut self) -> Result<(), String> {
            self.since.get_or_insert_with(Instant::now);
            std::thread::sleep(Duration::from_millis(10));
            Ok(())
        }

        pub fn pause(&mut self) {
            self.held = self.queued().unwrap_or(0) as f64;
            self.since = None;
        }

        pub fn discard(&mut self) {
            self.pause();
            self.held = 0.0;
        }
    }
}
