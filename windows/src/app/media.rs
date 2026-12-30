//! Windows' own media controls: the card by the volume slider and on the lock screen, and the
//! keyboard's media keys. Everything it shows, the phone already sends.

use std::sync::Arc;
use std::time::Duration;

use windows::core::{factory, Interface, Result, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::*;
use windows::Storage::Streams::{IRandomAccessStream, RandomAccessStreamReference};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::Shell::SHCreateMemStream;

use crate::art::Art;
use crate::protocol::{NowPlaying, Position, Transport};
use crate::receiver::{Live, Receiver};

pub struct Media {
    controls: SystemMediaTransportControls,
    shown: Option<Shown>,
}

#[derive(Clone)]
struct Shown {
    now: NowPlaying,
    art: Option<Arc<Art>>,
    position: Option<Position>,
    control: bool,
}

impl PartialEq for Shown {
    fn eq(&self, other: &Self) -> bool {
        let art = |s: &Self| s.art.as_ref().map(Arc::as_ptr);
        self.now == other.now
            && art(self) == art(other)
            && self.position == other.position
            && self.control == other.control
    }
}

impl Media {
    pub fn new(window: HWND, receiver: &Receiver) -> Result<Self> {
        let interop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window)? };
        controls.SetIsEnabled(false)?;
        // Both arrive on a thread of Windows' own; the receiver takes calls from any.
        let to = receiver.clone();
        controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, event| {
            use SystemMediaTransportControlsButton as Button;
            match event.ok()?.Button()? {
                Button::Play => to.send(Transport::Play),
                Button::Pause | Button::Stop => to.send(Transport::Pause),
                Button::Next => to.send(Transport::Next),
                Button::Previous => to.send(Transport::Previous),
                _ => {}
            }
            Ok(())
        }))?;
        let to = receiver.clone();
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(move |_, event| {
            let at: Duration = event.ok()?.RequestedPlaybackPosition()?.into();
            to.seek(at.as_millis() as u32);
            Ok(())
        }))?;
        Ok(Media { controls, shown: None })
    }

    pub fn update(&mut self, live: Option<&Live>) {
        let next = live.and_then(|l| {
            Some(Shown {
                now: l.now.clone()?,
                art: l.art.clone(),
                position: l.position,
                control: l.control,
            })
        });
        if next != self.shown {
            // The card is a courtesy: the popover has everything on it.
            let _ = self.publish(next.as_ref());
            self.shown = next;
        }
    }

    fn publish(&self, next: Option<&Shown>) -> Result<()> {
        let c = &self.controls;
        let display = c.DisplayUpdater()?;
        let Some(next) = next else {
            display.ClearAll()?;
            display.Update()?;
            c.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
            // Off, so the media keys go to whatever else is playing.
            return c.SetIsEnabled(false);
        };
        c.SetIsEnabled(true)?;
        c.SetIsPlayEnabled(next.control)?;
        c.SetIsPauseEnabled(next.control)?;
        c.SetIsNextEnabled(next.control)?;
        c.SetIsPreviousEnabled(next.control)?;
        c.SetPlaybackStatus(if next.now.playing {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        })?;

        let was = self.shown.as_ref();
        let art = |s: &Shown| s.art.as_ref().map(Arc::as_ptr);
        if was.is_none_or(|w| w.now != next.now || art(w) != art(next)) {
            display.SetType(MediaPlaybackType::Music)?;
            let music = display.MusicProperties()?;
            music.SetTitle(&HSTRING::from(next.now.display_title()))?;
            music.SetArtist(&HSTRING::from(&next.now.artist))?;
            music.SetAlbumTitle(&HSTRING::from(&next.now.album))?;
            let cover = next.art.as_ref().and_then(|a| thumbnail(&a.jpeg).ok());
            display.SetThumbnail(cover.as_ref())?;
            display.Update()?;
        }

        if let Some(position) = next.position.filter(|p| p.duration_ms > 0) {
            let span = |ms: f64| TimeSpan { Duration: (ms * 10_000.0) as i64 };
            let end = span(position.duration_ms as f64);
            let line = SystemMediaTransportControlsTimelineProperties::new()?;
            line.SetStartTime(span(0.0))?;
            line.SetMinSeekTime(span(0.0))?;
            line.SetPosition(span(position.current(next.now.playing)))?;
            line.SetMaxSeekTime(end)?;
            line.SetEndTime(end)?;
            c.UpdateTimelineProperties(&line)?;
        }
        Ok(())
    }
}

fn thumbnail(jpeg: &[u8]) -> Result<RandomAccessStreamReference> {
    unsafe {
        let memory = SHCreateMemStream(Some(jpeg)).ok_or_else(windows::core::Error::from_thread)?;
        let stream: IRandomAccessStream =
            CreateRandomAccessStreamOverStream(&memory, BSOS_DEFAULT)?;
        RandomAccessStreamReference::CreateFromStream(&stream.cast::<IRandomAccessStream>()?)
    }
}
