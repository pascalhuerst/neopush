//! Projects and settings on the SD card.
//!
//! The card is slow and unpredictable (a write can take hundreds of
//! milliseconds), and the sequencer must never wait for it. So the work is
//! split in two:
//!
//! - [`run`], a background task, owns the card. It reads and writes whole
//!   files between the card and one transfer buffer in the SDRAM.
//! - [`Client`], used by the main loop, lets the sequencer core save into and
//!   load from that buffer, which takes no time, and hands the buffer to the
//!   task. A project that is about to be loaded at the next bar line is
//!   fetched ahead, so the switch itself happens on time.
//!
//! On the card everything is in the directory `NEOPUSH`: `PROJ01.NPP` to
//! `PROJ64.NPP` and `SETTINGS.NPS`, with the same content as the files the
//! Linux app writes (`project-01.npp`, `settings.nps`). The card must be FAT
//! formatted (FAT16 or FAT32, with or without a partition table).
//!
//! A file is written under a temporary name and renamed when complete. The
//! file system is mounted anew for every operation and nothing is cached in
//! between, so pulling or swapping the card while nothing is being written
//! is safe. The board has no card-detect switch in use: an idle card is
//! checked every two seconds.

use core::fmt::Write as _;
use core::sync::atomic::{AtomicU8, Ordering};

use aligned::{Aligned, A4};
use block_device_driver::BlockDevice as _;
use block_device_adapters::{BufStream, StreamSlice};
use embassy_stm32::sdmmc::Sdmmc;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::{with_timeout, Delay, Duration, Timer};
use embedded_fatfs::{FileSystem, FsOptions};
use embedded_io_async::{Read, Write};
use neopush_core::app::{App, Request, SETTINGS_SLOT};
use neopush_core::hal::{MidiOut, Storage};
use sdio::sd::Card as SdCard;

use crate::crumb::{self, Stage};

/// Card clock. The board's wiring is good for the 25 MHz class.
const CLOCK_HZ: u32 = 24_000_000;
/// How often an idle or missing card is looked at.
const CHECK_EVERY: Duration = Duration::from_secs(2);
/// Shown on the project screen while there is no card.
pub const NO_CARD: &str = "NO SD CARD - projects cannot be saved or loaded";
/// Shown when the card is left alone after a crash, see `neopush.rs`.
pub const CARD_IGNORED: &str = "SD CARD NOT USED after a crash - power off and on to retry";
/// Project slots on the card.
const SLOTS: u8 = 64;
const DIR: &str = "NEOPUSH";

type Device<'a> = sdio::BlockDevice<SdCard, &'a mut Sdmmc<'static>, Delay, 512>;

/// What the transfer buffer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Nothing,
    /// The complete file of this slot, as on the card.
    File(u8),
    /// This slot has no file on the card.
    Missing(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Read the slot's file into the buffer.
    Fetch(u8),
    /// Write the buffer into the slot's file.
    Store(u8),
}

/// State shared by the task and the main loop. Whoever holds the lock owns
/// the buffer; the task holds it for as long as it talks to the card.
pub struct Shared {
    buf: &'static mut [u8],
    len: usize,
    content: Content,
    job: Option<Job>,
    /// A usable card is present.
    mounted: bool,
    /// Bit per project slot that has a file.
    slots: u64,
    /// For the main loop: a card was just mounted and the buffer holds its settings.
    just_mounted: bool,
    /// For the main loop: the card went away.
    just_lost: bool,
    /// For the main loop: the last store did not reach the card.
    store_failed: bool,
}

pub struct Card {
    shared: Mutex<NoopRawMutex, Shared>,
    wake: Signal<NoopRawMutex, ()>,
}

impl Card {
    /// `buffer` is the transfer buffer; it limits the size of a project file.
    pub fn new(buffer: &'static mut [u8]) -> Self {
        Self {
            shared: Mutex::new(Shared {
                buf: buffer,
                len: 0,
                content: Content::Nothing,
                job: None,
                mounted: false,
                slots: 0,
                just_mounted: false,
                just_lost: false,
                store_failed: false,
            }),
            wake: Signal::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Main loop side
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamError {
    /// No usable card.
    NoCard,
    /// The project does not fit into the transfer buffer.
    TooBig,
    /// The buffer does not hold the requested slot.
    NotLoaded,
}

/// The transfer buffer as the core's `Storage`.
struct Ram<'a> {
    shared: &'a mut Shared,
    pos: usize,
    writing: Option<u8>,
}

impl Storage for Ram<'_> {
    type Error = RamError;

    fn begin_write(&mut self, slot: u8) -> Result<(), RamError> {
        if !self.shared.mounted {
            return Err(RamError::NoCard);
        }
        self.shared.content = Content::Nothing;
        self.shared.len = 0;
        self.writing = Some(slot);
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> Result<(), RamError> {
        let len = self.shared.len;
        let Some(room) = self.shared.buf.get_mut(len..len + data.len()) else {
            self.writing = None;
            return Err(RamError::TooBig);
        };
        room.copy_from_slice(data);
        self.shared.len += data.len();
        Ok(())
    }

    fn end_write(&mut self) -> Result<(), RamError> {
        let slot = self.writing.take().ok_or(RamError::TooBig)?;
        self.shared.content = Content::File(slot);
        self.shared.job = Some(Job::Store(slot));
        Ok(())
    }

    fn begin_read(&mut self, slot: u8) -> Result<bool, RamError> {
        self.pos = 0;
        match self.shared.content {
            Content::File(s) if s == slot => Ok(true),
            Content::Missing(s) if s == slot => Ok(false),
            _ if !self.shared.mounted => Err(RamError::NoCard),
            _ => Err(RamError::NotLoaded),
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, RamError> {
        let data = &self.shared.buf[self.pos..self.shared.len];
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        self.pos += n;
        Ok(n)
    }
}

/// The main loop's end: turns the core's storage requests into buffer
/// hand-overs. Nothing here ever waits.
pub struct Client {
    card: &'static Card,
    /// Requests the card was too busy for, oldest first.
    queue: [Option<Request>; 4],
}

impl Client {
    pub fn new(card: &'static Card) -> Self {
        Self { card, queue: [None; 4] }
    }

    fn push(&mut self, request: Request) {
        match self.queue.iter_mut().find(|q| q.is_none()) {
            Some(free) => *free = Some(request),
            None => log::warn!("card: too many storage requests waiting, dropped {:?}", request),
        }
    }

    fn pop(&mut self) {
        self.queue.rotate_left(1);
        self.queue[self.queue.len() - 1] = None;
    }

    /// Call once per main loop turn, after `App::poll`. Returns how many
    /// MIDI messages could not be sent while a project was loaded.
    pub fn service<S: MidiOut>(&mut self, app: &mut App, now_us: u64, out: &mut S) -> u32 {
        while let Some(request) = app.take_request() {
            self.push(request);
        }
        // Busy card: everything waits, the sequencer does not.
        let Ok(mut shared) = self.card.shared.try_lock() else { return 0 };
        let mut dropped = 0;

        if core::mem::take(&mut shared.just_mounted) {
            app.set_project_slots(shared.slots);
            app.load_settings(&mut ram(&mut shared));
            app.set_storage_problem(None);
        }
        if core::mem::take(&mut shared.just_lost) {
            app.set_project_slots(0);
            app.set_storage_problem(Some(NO_CARD));
            app.notify("SD card removed");
        }
        if core::mem::take(&mut shared.store_failed) {
            app.set_project_slots(shared.slots);
            app.storage_failed("SAVE FAILED - SD card error, project not stored");
        }

        while shared.job.is_none() {
            match self.queue[0] {
                Some(Request::SaveProject(_) | Request::SaveSettings) if !shared.mounted => {
                    // Say why, instead of the core's general "save failed".
                    app.storage_failed("NOT SAVED - no usable SD card (see console)");
                }
                Some(Request::SaveProject(slot)) => app.save_project(slot, &mut ram(&mut shared)),
                Some(Request::SaveSettings) => app.save_settings(&mut ram(&mut shared)),
                Some(Request::LoadProject(slot)) => {
                    let ready = matches!(shared.content, Content::File(s) | Content::Missing(s) if s == slot);
                    if !ready && shared.mounted {
                        // Not fetched ahead (or the buffer was needed for a
                        // save in between): fetch now, load when it is there.
                        shared.job = Some(Job::Fetch(slot));
                        break;
                    }
                    // Without a card this reports the failure on the display.
                    dropped += app.load_project(slot, &mut ram(&mut shared), out).is_err() as u32;
                    // A load happens on the bar line; play on from there right away.
                    dropped += app.poll(now_us, out).is_err() as u32;
                }
                None => {
                    // Idle: fetch the project that is waiting for its bar line.
                    if let Some(slot) = app.pending_load().filter(|_| shared.mounted) {
                        if !matches!(shared.content, Content::File(s) | Content::Missing(s) if s == slot) {
                            shared.job = Some(Job::Fetch(slot));
                        }
                    }
                    break;
                }
            }
            self.pop();
        }
        if shared.job.is_some() {
            self.card.wake.signal(());
        }
        dropped
    }
}

fn ram(shared: &mut Shared) -> Ram<'_> {
    Ram { shared, pos: 0, writing: None }
}

// ---------------------------------------------------------------------------
// Card side
// ---------------------------------------------------------------------------

/// Why an operation on the card ended early. Details go to the console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Failed;

fn failed<E: core::fmt::Debug>(what: &'static str) -> impl Fn(E) -> Failed {
    move |e| {
        log::warn!("card: {} failed: {:?}", what, e);
        Failed
    }
}

/// `PROJ01.NPP` .. `PROJ64.NPP`, `SETTINGS.NPS`; `tmp` gives the name a file
/// has while it is being written.
fn file_name(slot: u8, tmp: bool) -> names::Name {
    names::Name::new(slot, tmp)
}

mod names {
    use super::SETTINGS_SLOT;

    /// A short (8.3) file name without allocation.
    pub struct Name([u8; 12], usize);

    impl Name {
        pub fn new(slot: u8, tmp: bool) -> Self {
            let mut name = [0u8; 12];
            let ext: &[u8; 3] = match (tmp, slot == SETTINGS_SLOT) {
                (true, _) => b"TMP",
                (false, true) => b"NPS",
                (false, false) => b"NPP",
            };
            let len = if slot == SETTINGS_SLOT {
                name[..9].copy_from_slice(b"SETTINGS.");
                9
            } else {
                name[..7].copy_from_slice(b"PROJ00.");
                let number = slot + 1;
                name[4] = b'0' + number / 10 % 10;
                name[5] = b'0' + number % 10;
                7
            };
            name[len..len + 3].copy_from_slice(ext);
            Self(name, len + 3)
        }

        pub fn as_str(&self) -> &str {
            // Only ASCII is ever put in.
            core::str::from_utf8(&self.0[..self.1]).unwrap_or("")
        }
    }

    /// The project slot a directory entry's short name belongs to, and
    /// whether it is a temporary file.
    pub fn parse(name: &[u8]) -> Option<(u8, bool)> {
        let (stem, ext) = (name.get(..7)?, name.get(7..)?);
        if !stem[..4].eq_ignore_ascii_case(b"PROJ") || stem[6] != b'.' || !stem[4].is_ascii_digit() || !stem[5].is_ascii_digit() {
            return None;
        }
        let number = (stem[4] - b'0') * 10 + (stem[5] - b'0');
        let tmp = ext.eq_ignore_ascii_case(b"TMP");
        if number == 0 || number > super::SLOTS || !(tmp || ext.eq_ignore_ascii_case(b"NPP")) {
            return None;
        }
        Some((number - 1, tmp))
    }
}

/// Where the FAT volume is on the card: `(first byte, end byte)`. Cards come
/// with a partition table (the usual case) or with the file system directly
/// in block 0.
async fn find_volume(device: &mut Device<'_>) -> Result<(u64, u64), Failed> {
    let size = device.size().await.map_err(failed("reading the card size"))?;
    let mut block = [Aligned::<A4, _>([0u8; 512])];
    device.read(0, &mut block).await.map_err(failed("reading block 0"))?;
    let b: &[u8; 512] = &block[0];
    let bytes_per_sector = u16::from_le_bytes([b[11], b[12]]);
    if matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096) && (b[0] == 0xEB || b[0] == 0xE9) {
        return Ok((0, size));
    }
    if b[510] == 0x55 && b[511] == 0xAA {
        for entry in b[0x1BE..0x1FE].as_chunks::<16>().0 {
            let kind = entry[4];
            let first = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as u64;
            let count = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as u64;
            // FAT16 and FAT32 partition types.
            if matches!(kind, 0x04 | 0x06 | 0x0B | 0x0C | 0x0E) && first != 0 && count != 0 {
                return Ok((first * 512, ((first + count) * 512).min(size)));
            }
        }
    }
    log::warn!(
        "card: no FAT partition found (block 0 ends {:02x}{:02x}, partition types {:02x} {:02x} {:02x} {:02x}) - format the card as FAT32, not exFAT",
        b[510], b[511], b[0x1C2], b[0x1D2], b[0x1E2], b[0x1F2]
    );
    Err(Failed)
}

mod heapless_debug {
    /// A short piece of formatted text without allocation.
    pub struct Text([u8; 48], usize);

    impl Text {
        pub fn new() -> Self {
            Self([0; 48], 0)
        }
        pub fn as_str(&self) -> &str {
            core::str::from_utf8(&self.0[..self.1]).unwrap_or("?")
        }
        /// Never 0, so 0 can mean "no text".
        pub fn hash(&self) -> u8 {
            self.0[..self.1].iter().fold(7u8, |h, &b| h.wrapping_mul(31).wrapping_add(b)) | 1
        }
    }

    impl core::fmt::Write for Text {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &b in s.as_bytes().iter().filter(|b| b.is_ascii()) {
                if self.1 < self.0.len() {
                    self.0[self.1] = b;
                    self.1 += 1;
                }
            }
            Ok(())
        }
    }
}

/// What to do with a mounted card.
enum Op<'a> {
    /// Find out which slots have files; finish interrupted writes.
    Scan,
    Fetch(u8, &'a mut [u8]),
    Store(u8, &'a [u8]),
}

/// Result of an [`Op`].
enum Done {
    Slots(u64),
    /// File length, `None` if there is no such file.
    Fetched(Option<usize>),
    Stored,
}

/// Mounts the file system, does one thing, and leaves nothing open.
async fn with_card(device: &mut Device<'_>, op: Op<'_>) -> Result<Done, Failed> {
    // If the card makes the firmware crash or hang, the next start knows.
    crumb::stage_from(Stage::Running, Stage::Card);
    let result = mounted(device, op).await;
    crumb::stage_from(Stage::Card, Stage::Running);
    result
}

async fn mounted(device: &mut Device<'_>, op: Op<'_>) -> Result<Done, Failed> {
    let (start, end) = find_volume(device).await?;
    let stream = StreamSlice::new(BufStream::<_, 512>::new(device), start, end)
        .await
        .map_err(failed("opening the partition"))?;
    let fs = FileSystem::new(stream, FsOptions::new()).await.map_err(failed("mounting"))?;
    let root = fs.root_dir();
    let dir = match root.open_dir(DIR).await {
        Ok(dir) => dir,
        Err(embedded_fatfs::Error::NotFound) => root.create_dir(DIR).await.map_err(failed("creating the NEOPUSH directory"))?,
        Err(e) => return Err(failed("opening the NEOPUSH directory")(e)),
    };

    let done = match op {
        Op::Scan => {
            let (mut files, mut temporary) = (0u64, 0u64);
            let mut entries = dir.iter();
            while let Some(entry) = entries.next().await {
                let entry = entry.map_err(failed("reading the directory"))?;
                if let Some((slot, tmp)) = names::parse(entry.short_file_name_as_bytes()).filter(|_| entry.is_file()) {
                    *(if tmp { &mut temporary } else { &mut files }) |= 1 << slot;
                }
            }
            // A temporary file without its project: the power went between
            // removing the old file and renaming the new, complete one.
            let orphans = temporary & !files;
            for slot in (0..SLOTS).filter(|s| orphans & (1 << s) != 0) {
                log::info!("card: completing the interrupted save of project {}", slot + 1);
                dir.rename(file_name(slot, true).as_str(), &dir, file_name(slot, false).as_str())
                    .await
                    .map_err(failed("renaming"))?;
                files |= 1 << slot;
            }
            Done::Slots(files)
        }
        Op::Fetch(slot, buf) => match dir.open_file(file_name(slot, false).as_str()).await {
            Err(embedded_fatfs::Error::NotFound) => Done::Fetched(None),
            Err(e) => return Err(failed("opening a file")(e)),
            Ok(mut file) => {
                let mut len = 0;
                loop {
                    // Block sized steps keep each card access short.
                    let end = (len + 512).min(buf.len());
                    match file.read(&mut buf[len..end]).await.map_err(failed("reading a file"))? {
                        0 => break,
                        n => len += n,
                    }
                    if len == buf.len() {
                        // Not one of ours. Hand over an empty file, which
                        // the core rejects as damaged, instead of retrying.
                        log::warn!("card: file of slot {} is larger than {} bytes, ignored", slot, buf.len());
                        len = 0;
                        break;
                    }
                }
                Done::Fetched(Some(len))
            }
        },
        Op::Store(slot, data) => {
            let (tmp, name) = (file_name(slot, true), file_name(slot, false));
            let mut file = dir.create_file(tmp.as_str()).await.map_err(failed("creating a file"))?;
            file.truncate().await.map_err(failed("truncating a file"))?;
            for chunk in data.chunks(512) {
                file.write_all(chunk).await.map_err(failed("writing a file"))?;
            }
            file.flush().await.map_err(failed("finishing a file"))?;
            drop(file);
            // Replace the old file only now that the new one is complete.
            match dir.remove(name.as_str()).await {
                Ok(()) | Err(embedded_fatfs::Error::NotFound) => {}
                Err(e) => return Err(failed("removing the old file")(e)),
            }
            dir.rename(tmp.as_str(), &dir, name.as_str()).await.map_err(failed("renaming"))?;
            Done::Stored
        }
    };
    drop(dir);
    drop(root);
    fs.unmount().await.map_err(failed("unmounting"))?;
    Ok(done)
}

/// Serves one inserted card until it fails or disappears.
async fn serve(sdmmc: &mut Sdmmc<'static>, card: &Card) -> Result<(), Failed> {
    // Without a card this fails every two seconds, so the reason is only
    // printed when it changes.
    static LAST_REASON: AtomicU8 = AtomicU8::new(0);
    let mut device: Device<'_> = match sdio::BlockDevice::new_sd_card(sdmmc, CLOCK_HZ, Delay).await {
        Ok(device) => {
            LAST_REASON.store(0, Ordering::Relaxed);
            device
        }
        Err(e) => {
            // The error type has no stable numbering; its debug text does.
            let mut text = heapless_debug::Text::new();
            let _ = write!(text, "{:?}", e);
            if LAST_REASON.swap(text.hash(), Ordering::Relaxed) != text.hash() {
                log::warn!("card: no usable card ({}). Is one inserted? Trying again every 2 s.", text.as_str());
            }
            return Err(Failed);
        }
    };
    let megabytes = device.size().await.map_err(failed("reading the card size"))? / (1024 * 1024);

    {
        let mut shared = card.shared.lock().await;
        let Done::Slots(slots) = with_card(&mut device, Op::Scan).await? else { return Err(Failed) };
        let shared = &mut *shared;
        shared.content = match with_card(&mut device, Op::Fetch(SETTINGS_SLOT, shared.buf)).await? {
            Done::Fetched(Some(len)) => {
                shared.len = len;
                Content::File(SETTINGS_SLOT)
            }
            _ => Content::Missing(SETTINGS_SLOT),
        };
        shared.slots = slots;
        shared.mounted = true;
        shared.just_mounted = true;
        shared.job = None;
        log::info!("card: {} MB, {} projects", megabytes, slots.count_ones());
    }

    loop {
        if with_timeout(CHECK_EVERY, card.wake.wait()).await.is_err() {
            // Idle: is the card still there?
            let mut block = [Aligned::<A4, _>([0u8; 512])];
            device.read(0, &mut block).await.map_err(failed("checking the card"))?;
            continue;
        }
        let mut shared = card.shared.lock().await;
        let shared = &mut *shared;
        match shared.job {
            None => {}
            Some(Job::Fetch(slot)) => {
                shared.content = Content::Nothing;
                let started = embassy_time::Instant::now();
                let Done::Fetched(len) = with_card(&mut device, Op::Fetch(slot, shared.buf)).await? else { return Err(Failed) };
                shared.len = len.unwrap_or(0);
                shared.content = if len.is_some() { Content::File(slot) } else { Content::Missing(slot) };
                shared.job = None;
                log::info!("card: fetched slot {} ({} bytes) in {} ms", slot, shared.len, started.elapsed().as_millis());
            }
            Some(Job::Store(slot)) => {
                let started = embassy_time::Instant::now();
                with_card(&mut device, Op::Store(slot, &shared.buf[..shared.len])).await?;
                if slot < SLOTS {
                    shared.slots |= 1 << slot;
                }
                shared.job = None;
                log::info!("card: stored slot {} ({} bytes) in {} ms", slot, shared.len, started.elapsed().as_millis());
            }
        }
    }
}

/// The card task: waits for a card, serves it, and starts over when it
/// fails or is pulled.
pub async fn run(mut sdmmc: Sdmmc<'static>, card: &'static Card) -> ! {
    loop {
        let _ = serve(&mut sdmmc, card).await;
        {
            let mut shared = card.shared.lock().await;
            if shared.mounted {
                log::warn!("card: gone");
                shared.just_lost = true;
            }
            // A store that did not finish is lost; say so.
            shared.store_failed |= matches!(shared.job, Some(Job::Store(_)));
            shared.mounted = false;
            shared.job = None;
            shared.content = Content::Nothing;
            shared.slots = 0;
        }
        Timer::after(CHECK_EVERY).await;
    }
}
