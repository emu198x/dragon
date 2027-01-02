//! The DragonDOS cartridge's WD2797 disk controller and the drives behind it.
//!
//! Timing comes from two sources:
//!
//! - Dragon Data's DragonDOS cartridge circuit: a 4 MHz crystal and two
//!   flip-flops clock the WD2797 at 1 MHz. Its 5/8 pin is grounded and its
//!   READY pin is tied to +5 V, so a byte takes 32 µs in double density and the
//!   chip never reports "not ready". DRQ drives the cartridge line (PIA1 CB1)
//!   and INTRQ, gated by latch bit 5, drives NMI.
//! - Western Digital, *1986 Storage Management Products Handbook*, WD279X-02,
//!   pages 1-91 to 1-116: the command flow charts and timing tables.
//!
//! The controller's crystal has nothing to do with the SAM's, so machine time
//! arrives in SAM master ticks and becomes whole 1 MHz controller clocks with
//! the remainder carried. Nothing here counts CPU cycles, so the disk keeps its
//! speed when the SAM runs the CPU faster.

use super::{DRAGON_DISK_DRIVES, DragonDiskError, DragonDiskSummary, NO_CARTRIDGE_BUS_VALUE};
use format198x_dragon_data_dragon_disk::DragonDiskImage;
use serde::{Deserialize, Serialize};

pub(super) const WD_STATUS_BUSY: u8 = 0x01;
pub(super) const WD_STATUS_DRQ: u8 = 0x02;
pub(super) const WD_STATUS_INDEX: u8 = 0x02;
pub(super) const WD_STATUS_TRACK_ZERO: u8 = 0x04;
pub(super) const WD_STATUS_LOST_DATA: u8 = 0x04;
/// Record Not Found in Type II and III status, Seek Error in Type I.
pub(super) const WD_STATUS_RECORD_NOT_FOUND: u8 = 0x10;
pub(super) const WD_STATUS_WRITE_PROTECT: u8 = 0x40;
const WD_STATUS_NOT_READY: u8 = 0x80;

/// Latch bits, from the cartridge circuit.
const LATCH_SINGLE_DENSITY: u8 = 0x08;
const LATCH_NMI_ENABLE: u8 = 0x20;

/// Controller clocks per SAM master tick: 1 MHz / 14.318180 MHz, reduced.
const CLOCKS_PER_TICK_NUMERATOR: u32 = 50_000;
const CLOCKS_PER_TICK_DENOMINATOR: u32 = 715_909;

/// One byte at 250 kbit/s, the double-density rate of a 5.25-inch drive.
pub(super) const DOUBLE_DENSITY_BYTE_US: u32 = 32;
/// One turn at 300 rpm.
pub(super) const REVOLUTION_US: u32 = 200_000;
/// How long the index hole keeps the line active. The drive sets this, and no
/// source here gives a figure; only its start affects command timing.
pub(super) const INDEX_PULSE_US: u32 = 4_000;
/// Raw bytes that fit in one double-density turn.
pub(super) const RAW_TRACK_BYTES: usize = (REVOLUTION_US / DOUBLE_DENSITY_BYTE_US) as usize;

/// Time from a command write until Busy is valid: 6 µs in MFM, doubled at 1 MHz
/// (page 1-109). A command does nothing visible sooner than this.
const COMMAND_START_US: u32 = 12;
/// Head settling, 15 ms, doubled at 1 MHz (table 2).
const HEAD_SETTLE_US: u32 = 30_000;
/// Table 3's 1 MHz column, by r1 and r0.
const STEP_US: [u32; 4] = [6_000, 12_000, 20_000, 30_000];
/// INTRQ follows a written sector's last CRC byte by 8 to 12 µs at 2 MHz (page
/// 1-105), so 16 to 24 µs here. This is the middle.
const WRITE_INTRQ_US: u32 = 20;
/// Index holes that end an ID search: five, or six for Read Address.
const SEARCH_INDEX_HOLES: u8 = 5;
const READ_ADDRESS_INDEX_HOLES: u8 = 6;

/// The track DSKINIT writes, as byte counts read from the format table in the
/// DragonDOS 1.0 ROM at $DDF8. A VDK file holds only sector contents, so every
/// mounted disk takes this layout. It starts at the index hole with 54 bytes of
/// $4E, 9 of $00, 3 of $C2, $FC and 32 of $4E.
const TRACK_LEAD_BYTES: u32 = 54 + 9 + 3 + 1 + 32;
/// Before each ID field: 8 bytes of $00, then 3 of $A1.
const ID_LEAD_BYTES: u32 = 8 + ID_SYNC_BYTES;
const ID_SYNC_BYTES: u32 = 3;
/// $FE, track, side, sector, length and two CRC bytes.
const ID_FIELD_BYTES: u32 = 7;
/// After the ID field: 22 of $4E, 12 of $00, 3 of $A1, then the data mark.
const DATA_LEAD_BYTES: u32 = 22 + 12 + 3 + 1;
/// Two CRC bytes, then 24 of $4E.
const DATA_TAIL_BYTES: u32 = 2 + 24;
const SECTOR_OVERHEAD_BYTES: u32 =
    ID_LEAD_BYTES + ID_FIELD_BYTES + DATA_LEAD_BYTES + DATA_TAIL_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum StatusKind {
    TypeI,
    Data,
}

/// Where the current command has got to. `timer_us` counts down to the next
/// step; a phase that waits for the index hole has no timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Idle,
    /// The command register has been written.
    Starting,
    /// A step pulse has gone out; the step rate is running.
    Stepping,
    /// A step outwards found the head already over track 0.
    AtTrackZero,
    /// The head is settling before a verify, or because the E flag is set.
    Settling,
    /// Reading ID fields. The timer runs to the end of the one wanted.
    Searching,
    /// Reading a sector: the timer runs to the next assembled byte.
    ReadingSector,
    /// Passing a sector's CRC.
    EndingRead,
    /// Two gap bytes before a written sector's first DRQ.
    RequestingWrite,
    /// Eight gap bytes in which the CPU must supply the first byte.
    AwaitingFirstByte,
    /// The rest of the gap, the sync bytes and the data mark.
    WritingDataMark,
    WritingSector,
    /// Writing a sector's CRC and final byte.
    EndingWrite,
    /// Three byte times in which the CPU must supply a track's first byte.
    AwaitingTrackByte,
    /// A track write waits for the index hole.
    AwaitingIndex,
    WritingTrack,
    ReadingAddress,
}

/// The disk controller's progress through a command, and where the disk is.
///
/// Save states carry this after the older board payload, which has no room for
/// it. Without it a [`super::DragonState`] restores a command in progress from
/// what the older payload says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DragonDiskTiming {
    phase: Phase,
    timer_us: u32,
    /// Part of a controller clock, in units of 1/715,909.
    clock_remainder: u32,
    /// Time since the index hole.
    rotation_us: u32,
    index_holes: u8,
    command: u8,
    step_in: bool,
    /// The cylinder each drive's head is over. `None` after loading a save that
    /// did not record it: the track register stood for the head then.
    head_track: [Option<u8>; DRAGON_DISK_DRIVES],
    interrupt_on_index: bool,
    /// Force Interrupt's I3 holds INTRQ until another Force Interrupt.
    interrupt_held: bool,
    drq: bool,
    /// Data bytes moved between the disk and the data register.
    transferred: u32,
}

impl DragonDiskTiming {
    const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            timer_us: 0,
            clock_remainder: 0,
            rotation_us: 0,
            index_holes: 0,
            command: 0,
            step_in: false,
            head_track: [Some(0); DRAGON_DISK_DRIVES],
            interrupt_on_index: false,
            interrupt_held: false,
            drq: false,
            transferred: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "SavedController", into = "SavedController")]
pub(super) struct DragonDosController {
    status: u8,
    status_kind: StatusKind,
    track: u8,
    sector: u8,
    data: u8,
    control: u8,
    selected_drive: usize,
    selected_side: u8,
    sector_buffer: Vec<u8>,
    intrq: bool,
    pending_nmi_edge: bool,
    pub(super) disks: [Option<DragonDiskImage>; DRAGON_DISK_DRIVES],
    write_protected: [bool; DRAGON_DISK_DRIVES],
    timing: DragonDiskTiming,
}

impl DragonDosController {
    pub(super) fn new() -> Self {
        Self {
            status: 0,
            status_kind: StatusKind::TypeI,
            track: 0,
            sector: 1,
            data: 0,
            control: 0,
            selected_drive: 0,
            selected_side: 0,
            sector_buffer: Vec::new(),
            intrq: false,
            pending_nmi_edge: false,
            disks: [None, None, None, None],
            write_protected: [false; DRAGON_DISK_DRIVES],
            timing: DragonDiskTiming::new(),
        }
    }

    pub(super) const fn timing(&self) -> &DragonDiskTiming {
        &self.timing
    }

    pub(super) fn restore_timing(&mut self, mut timing: DragonDiskTiming) {
        timing.rotation_us %= REVOLUTION_US;
        timing.clock_remainder %= CLOCKS_PER_TICK_DENOMINATOR;
        if timing.phase == Phase::Idle {
            self.status &= !WD_STATUS_BUSY;
        } else {
            self.status |= WD_STATUS_BUSY;
        }
        self.timing = timing;
    }

    pub(super) fn insert_disk(
        &mut self,
        drive: usize,
        image: DragonDiskImage,
    ) -> Result<(), DragonDiskError> {
        let Some(slot) = self.disks.get_mut(drive) else {
            return Err(DragonDiskError::DriveOutOfRange { drive });
        };
        *slot = Some(image);
        self.write_protected[drive] = false;
        if drive == self.selected_drive {
            self.timing.rotation_us = 0;
        }
        self.aim_search();
        Ok(())
    }

    pub(super) fn eject_disk(&mut self, drive: usize) -> Result<(), DragonDiskError> {
        let Some(slot) = self.disks.get_mut(drive) else {
            return Err(DragonDiskError::DriveOutOfRange { drive });
        };
        *slot = None;
        self.write_protected[drive] = false;
        self.aim_search();
        Ok(())
    }

    pub(super) fn set_write_protected(
        &mut self,
        drive: usize,
        protected: bool,
    ) -> Result<(), DragonDiskError> {
        let Some(slot) = self.write_protected.get_mut(drive) else {
            return Err(DragonDiskError::DriveOutOfRange { drive });
        };
        *slot = protected;
        Ok(())
    }

    pub(super) fn disk_summary(&self, drive: usize) -> Option<DragonDiskSummary> {
        self.disk_image(drive).map(|image| DragonDiskSummary {
            tracks: image.tracks,
            sides: image.sides,
            sectors_per_track: image.sectors_per_track,
            sector_size: image.sector_size,
        })
    }

    pub(super) fn disk_image(&self, drive: usize) -> Option<&DragonDiskImage> {
        self.disks.get(drive)?.as_ref()
    }

    pub(super) fn read(&mut self, offset: u8) -> u8 {
        match offset & 0x0f {
            0x00 => {
                if !self.timing.interrupt_held {
                    self.intrq = false;
                }
                self.current_status()
            }
            0x01 => self.track,
            0x02 => self.sector,
            0x03 => {
                self.timing.drq = false;
                self.data
            }
            0x08 => self.control_status(),
            _ => NO_CARTRIDGE_BUS_VALUE,
        }
    }

    pub(super) fn write(&mut self, offset: u8, value: u8) {
        match offset & 0x0f {
            0x00 => self.write_command(value),
            0x01 => {
                self.track = value;
                self.aim_search();
            }
            0x02 => {
                self.sector = value;
                self.aim_search();
            }
            0x03 => {
                self.timing.drq = false;
                self.data = value;
            }
            0x08 => self.write_control(value),
            _ => {}
        }
    }

    fn write_command(&mut self, command: u8) {
        if command & 0xf0 == 0xd0 {
            self.force_interrupt(command);
            return;
        }
        if self.status & WD_STATUS_BUSY != 0 {
            return;
        }
        if !self.timing.interrupt_held {
            self.intrq = false;
            self.pending_nmi_edge = false;
        }
        self.timing.command = command;
        self.timing.drq = false;
        self.timing.transferred = 0;
        self.status = WD_STATUS_BUSY;
        if command & 0x80 == 0 {
            self.status_kind = StatusKind::TypeI;
        } else {
            self.status_kind = StatusKind::Data;
            self.selected_side = u8::from(command & 0x02 != 0);
        }
        let head = &mut self.timing.head_track[self.selected_drive];
        head.get_or_insert(self.track);
        self.wait(Phase::Starting, COMMAND_START_US);
    }

    fn force_interrupt(&mut self, command: u8) {
        if self.status & WD_STATUS_BUSY == 0 {
            self.status = 0;
            self.status_kind = StatusKind::TypeI;
        }
        self.status &= !WD_STATUS_BUSY;
        self.wait(Phase::Idle, 0);
        // I0 and I1 wait for READY to change, and the cartridge ties it high.
        self.timing.interrupt_on_index = command & 0x04 != 0;
        self.timing.interrupt_held = command & 0x08 != 0;
        if self.timing.interrupt_held {
            self.raise_intrq();
        } else {
            self.intrq = false;
            self.pending_nmi_edge = false;
        }
    }

    /// Let the disk turn for the time of one CPU cycle.
    pub(super) fn tick(&mut self, master_ticks: u64) {
        let ticks = u32::try_from(master_ticks).unwrap_or(0);
        let scaled = self.timing.clock_remainder + ticks * CLOCKS_PER_TICK_NUMERATOR;
        self.timing.clock_remainder = scaled % CLOCKS_PER_TICK_DENOMINATOR;
        self.advance(scaled / CLOCKS_PER_TICK_DENOMINATOR);
    }

    fn advance(&mut self, mut clocks: u32) {
        while clocks != 0 {
            let mut step = clocks.min(REVOLUTION_US - self.timing.rotation_us);
            if self.timing.timer_us != 0 {
                step = step.min(self.timing.timer_us);
            }
            clocks -= step;
            let due = self.timing.timer_us == step;
            self.timing.timer_us = self.timing.timer_us.saturating_sub(step);
            self.timing.rotation_us += step;
            if self.timing.rotation_us == REVOLUTION_US {
                self.timing.rotation_us = 0;
                self.index_hole();
            }
            if due {
                self.timer_expired();
            }
        }
    }

    fn index_hole(&mut self) {
        if self.disks[self.selected_drive].is_none() {
            return;
        }
        if self.timing.interrupt_on_index {
            self.raise_intrq();
        }
        match self.timing.phase {
            Phase::Searching => {
                self.timing.index_holes = self.timing.index_holes.saturating_add(1);
                let limit = if self.timing.command & 0xf0 == 0xc0 {
                    READ_ADDRESS_INDEX_HOLES
                } else {
                    SEARCH_INDEX_HOLES
                };
                if self.timing.index_holes >= limit {
                    self.status |= WD_STATUS_RECORD_NOT_FOUND;
                    self.complete();
                }
            }
            Phase::AwaitingIndex => {
                self.sector_buffer.clear();
                self.sector_buffer.resize(RAW_TRACK_BYTES, 0);
                self.write_track_byte();
            }
            Phase::WritingTrack => {
                self.format_current_track();
                self.timing.drq = false;
                self.complete();
            }
            _ => {}
        }
    }

    fn timer_expired(&mut self) {
        match self.timing.phase {
            Phase::Idle | Phase::AwaitingIndex => {}
            Phase::Starting => self.start_command(),
            Phase::Stepping => {
                if self.timing.command & 0xe0 == 0 {
                    self.step_towards_data();
                } else {
                    self.finish_steps();
                }
            }
            Phase::AtTrackZero => self.finish_steps(),
            Phase::Settling => {
                if self.timing.command & 0x80 == 0 {
                    self.start_search();
                } else {
                    self.start_transfer();
                }
            }
            Phase::Searching => self.id_found(),
            Phase::ReadingSector => self.read_sector_byte(),
            Phase::EndingRead | Phase::EndingWrite => {
                if self.timing.command & 0x10 == 0 {
                    self.complete();
                } else {
                    self.sector = self.sector.wrapping_add(1);
                    self.start_transfer();
                }
            }
            Phase::RequestingWrite => {
                self.timing.drq = true;
                self.wait(Phase::AwaitingFirstByte, 8 * self.byte_us());
            }
            Phase::AwaitingFirstByte => {
                if self.timing.drq {
                    self.lose_command();
                } else {
                    self.wait(
                        Phase::WritingDataMark,
                        (DATA_LEAD_BYTES - 10) * self.byte_us(),
                    );
                }
            }
            Phase::WritingDataMark | Phase::WritingSector => self.write_sector_byte(),
            Phase::AwaitingTrackByte => {
                if self.timing.drq {
                    self.lose_command();
                } else {
                    self.wait(Phase::AwaitingIndex, 0);
                }
            }
            Phase::WritingTrack => self.write_track_byte(),
            Phase::ReadingAddress => self.read_address_byte(),
        }
    }

    fn start_command(&mut self) {
        let command = self.timing.command;
        match command & 0xf0 {
            0x00 => {
                self.track = 0xff;
                self.data = 0;
                self.step_towards_data();
            }
            0x10 => self.step_towards_data(),
            0x20..=0x70 => {
                match command & 0x60 {
                    0x40 => self.timing.step_in = true,
                    0x60 => self.timing.step_in = false,
                    _ => {}
                }
                self.step(command & 0x10 != 0);
            }
            // Read Track needs the raw track, which a VDK file doesn't hold.
            0xe0 => self.complete(),
            _ if command & 0x04 != 0 => self.wait(Phase::Settling, HEAD_SETTLE_US),
            _ => self.start_transfer(),
        }
    }

    /// Restore and Seek: step until the track register equals the data register.
    fn step_towards_data(&mut self) {
        if self.track == self.data {
            self.finish_steps();
        } else {
            self.timing.step_in = self.data > self.track;
            self.step(true);
        }
    }

    fn step(&mut self, update_track: bool) {
        if update_track {
            self.track = if self.timing.step_in {
                self.track.wrapping_add(1)
            } else {
                self.track.wrapping_sub(1)
            };
        }
        let head = self.head_track();
        if head == 0 && !self.timing.step_in {
            // TR00 is active, so the steps end here without a pulse. The flow
            // chart (page 1-102) shows no delay either, but MAME and XRoar both
            // wait one step period, and XRoar notes that real code fails
            // without it.
            self.track = 0;
            self.wait(Phase::AtTrackZero, self.step_us());
            return;
        }
        self.timing.head_track[self.selected_drive] = Some(if self.timing.step_in {
            head.saturating_add(1)
        } else {
            head - 1
        });
        self.wait(Phase::Stepping, self.step_us());
    }

    const fn step_us(&self) -> u32 {
        STEP_US[(self.timing.command & 0x03) as usize]
    }

    fn finish_steps(&mut self) {
        if self.timing.command & 0x04 == 0 {
            self.complete();
        } else {
            self.wait(Phase::Settling, HEAD_SETTLE_US);
        }
    }

    /// Type II and III commands, once the head is loaded.
    fn start_transfer(&mut self) {
        let writes = self.timing.command & 0x20 != 0;
        if writes && self.write_protected[self.selected_drive] {
            self.status |= WD_STATUS_WRITE_PROTECT;
            self.complete();
        } else if self.timing.command & 0xf0 == 0xf0 {
            self.timing.drq = true;
            self.wait(Phase::AwaitingTrackByte, 3 * self.byte_us());
        } else {
            self.start_search();
        }
    }

    fn start_search(&mut self) {
        self.timing.index_holes = 0;
        self.timing.phase = Phase::Searching;
        self.aim_search();
    }

    /// Time the search to the end of the ID field it wants. With no such field
    /// on the track, or no disk, only index holes can end the search.
    fn aim_search(&mut self) {
        if self.timing.phase == Phase::Searching {
            self.timing.timer_us = self.time_to_id().unwrap_or(0);
        }
    }

    fn time_to_id(&self) -> Option<u32> {
        let disk = self.formatted_track()?;
        let command = self.timing.command;
        let wanted = match command & 0xc0 {
            0x80 => {
                let head = self.head_track();
                if head != self.track {
                    return None;
                }
                disk.sector(head, self.selected_side, self.sector)?;
                Some(slot_of_sector(self.sector, disk.sectors_per_track))
            }
            // Read Address takes whatever comes next.
            0xc0 => None,
            _ if self.head_track() != self.track => return None,
            _ => None,
        };
        // Read Address wants the time its first byte arrives instead.
        let length = if command & 0xc0 == 0xc0 {
            ID_SYNC_BYTES + 2
        } else {
            ID_SYNC_BYTES + ID_FIELD_BYTES
        };
        (0..u32::from(disk.sectors_per_track))
            .filter(|slot| wanted.is_none_or(|wanted| wanted == *slot))
            .map(|slot| self.time_to_sync(disk, slot))
            .min()
            .map(|sync| sync + length * self.byte_us())
    }

    /// Time until the sync bytes of the ID field in `slot` reach the head.
    fn time_to_sync(&self, disk: &DragonDiskImage, slot: u32) -> u32 {
        let position = id_sync_byte(disk, slot) * DOUBLE_DENSITY_BYTE_US;
        (position + REVOLUTION_US - self.timing.rotation_us) % REVOLUTION_US
    }

    /// The disk, if the head is over a track the controller can read.
    fn formatted_track(&self) -> Option<&DragonDiskImage> {
        let disk = self.disks[self.selected_drive].as_ref()?;
        let readable = self.control & LATCH_SINGLE_DENSITY == 0
            && self.head_track() < disk.tracks
            && self.selected_side < disk.sides;
        readable.then_some(disk)
    }

    fn id_found(&mut self) {
        match self.timing.command & 0xe0 {
            0x80 => {
                self.copy_sector_to_buffer();
                self.timing.transferred = 0;
                self.wait(Phase::ReadingSector, (DATA_LEAD_BYTES + 1) * self.byte_us());
            }
            0xa0 => {
                self.copy_sector_to_buffer();
                self.timing.transferred = 0;
                self.wait(Phase::RequestingWrite, 2 * self.byte_us());
            }
            0xc0 => self.start_read_address(),
            _ => self.complete(),
        }
    }

    fn copy_sector_to_buffer(&mut self) {
        self.sector_buffer.clear();
        if let Some(disk) = self.disks[self.selected_drive].as_ref()
            && let Some(sector) = disk.sector(self.track, self.selected_side, self.sector)
        {
            self.sector_buffer.extend_from_slice(sector);
        }
    }

    fn read_sector_byte(&mut self) {
        // The chip has assembled another byte, whether or not the last was read.
        if self.timing.drq {
            self.status |= WD_STATUS_LOST_DATA;
        }
        if self.deliver_byte() {
            self.wait(Phase::ReadingSector, self.byte_us());
        } else {
            self.wait(Phase::EndingRead, 2 * self.byte_us());
        }
    }

    /// Put the next buffered byte in the data register. Returns whether more
    /// follow.
    fn deliver_byte(&mut self) -> bool {
        let position = self.timing.transferred as usize;
        self.data = self.sector_buffer.get(position).copied().unwrap_or(0);
        self.timing.transferred = self.timing.transferred.saturating_add(1);
        self.timing.drq = true;
        position + 1 < self.sector_buffer.len()
    }

    fn start_read_address(&mut self) {
        let Some(disk) = self.formatted_track() else {
            return;
        };
        // The first byte is complete now, so its sync bytes passed five byte
        // times ago.
        let passed = (ID_SYNC_BYTES + 2) * self.byte_us();
        let sync = (self.timing.rotation_us + REVOLUTION_US - passed) % REVOLUTION_US;
        let Some(sector) = (1..=disk.sectors_per_track).find(|&sector| {
            let slot = slot_of_sector(sector, disk.sectors_per_track);
            id_sync_byte(disk, slot) * DOUBLE_DENSITY_BYTE_US == sync
        }) else {
            return;
        };
        let id = [
            self.head_track(),
            self.selected_side,
            sector,
            length_code(disk.sector_size),
        ];
        self.sector_buffer.clear();
        self.sector_buffer.extend_from_slice(&id);
        self.sector_buffer
            .extend_from_slice(&id_field_crc(&id).to_be_bytes());
        self.timing.transferred = 0;
        self.read_address_byte();
    }

    fn read_address_byte(&mut self) {
        if self.timing.transferred as usize >= self.sector_buffer.len() {
            self.sector = self.sector_buffer.first().copied().unwrap_or(0);
            self.complete();
            return;
        }
        if self.timing.drq {
            self.status |= WD_STATUS_LOST_DATA;
        }
        self.deliver_byte();
        // The command ends one byte after the last, so the CPU has time for it.
        self.wait(Phase::ReadingAddress, self.byte_us());
    }

    fn write_sector_byte(&mut self) {
        let position = self.timing.transferred as usize;
        let byte = self.take_written_byte();
        if let Some(slot) = self.sector_buffer.get_mut(position) {
            *slot = byte;
        }
        self.timing.transferred = self.timing.transferred.saturating_add(1);
        if position + 1 < self.sector_buffer.len() {
            self.timing.drq = true;
            self.wait(Phase::WritingSector, self.byte_us());
        } else {
            self.commit_written_sector();
            // This byte and the two CRC bytes still have to reach the disk.
            self.wait(Phase::EndingWrite, 3 * self.byte_us() + WRITE_INTRQ_US);
        }
    }

    /// The byte the CPU left in the data register, or a zero if it was late.
    fn take_written_byte(&mut self) -> u8 {
        if self.timing.drq {
            self.status |= WD_STATUS_LOST_DATA;
            0
        } else {
            self.data
        }
    }

    fn write_track_byte(&mut self) {
        let position = self.timing.transferred as usize;
        let byte = self.take_written_byte();
        if let Some(slot) = self.sector_buffer.get_mut(position) {
            *slot = byte;
        }
        self.timing.transferred = self.timing.transferred.saturating_add(1);
        self.timing.drq = true;
        // $F7 writes both CRC bytes.
        let bytes = if byte == 0xf7 { 2 } else { 1 };
        self.wait(Phase::WritingTrack, bytes * self.byte_us());
    }

    fn commit_written_sector(&mut self) {
        let Some(disk) = self.disks[self.selected_drive].as_mut() else {
            return;
        };
        if let Some(sector) = disk.sector_mut(self.track, self.selected_side, self.sector)
            && sector.len() == self.sector_buffer.len()
        {
            sector.copy_from_slice(&self.sector_buffer);
        }
    }

    /// Keep the sector contents of a newly written track. The image can't hold
    /// gaps, other sector numbers or a track outside its geometry; a sector the
    /// new track lacks reads as zeroes.
    fn format_current_track(&mut self) {
        let head = self.head_track();
        let side = self.selected_side;
        let length = (self.timing.transferred as usize).min(self.sector_buffer.len());
        let raw = &self.sector_buffer[..length];
        let Some(disk) = self.disks[self.selected_drive].as_mut() else {
            return;
        };
        for sector_number in 1..=disk.sectors_per_track {
            if let Some(sector) = disk.sector_mut(head, side, sector_number) {
                sector.fill(0);
            }
        }
        let size = usize::from(disk.sector_size);
        let code = length_code(disk.sector_size);
        let mut id = None;
        let mut position = 0;
        while let Some(offset) = raw[position..].iter().position(|&byte| byte == 0xf5) {
            position += offset + 1;
            match raw[position..] {
                [0xfe, track, id_side, sector, length, ..] => {
                    id = (track == head && id_side == side && length == code).then_some(sector);
                }
                [0xf8 | 0xfb, ref data @ ..] => {
                    if let Some(sector) = id.take()
                        && let Some(data) = data.get(..size)
                        && let Some(sector) = disk.sector_mut(head, side, sector)
                    {
                        sector.copy_from_slice(data);
                    }
                }
                _ => {}
            }
        }
    }

    fn lose_command(&mut self) {
        self.timing.drq = false;
        self.status |= WD_STATUS_LOST_DATA;
        self.complete();
    }

    fn complete(&mut self) {
        self.wait(Phase::Idle, 0);
        self.status &= !WD_STATUS_BUSY;
        self.raise_intrq();
    }

    fn wait(&mut self, phase: Phase, clocks: u32) {
        self.timing.phase = phase;
        self.timing.timer_us = clocks;
    }

    const fn byte_us(&self) -> u32 {
        if self.control & LATCH_SINGLE_DENSITY == 0 {
            DOUBLE_DENSITY_BYTE_US
        } else {
            2 * DOUBLE_DENSITY_BYTE_US
        }
    }

    fn head_track(&self) -> u8 {
        self.timing.head_track[self.selected_drive].unwrap_or(self.track)
    }

    fn write_control(&mut self, value: u8) {
        let was_nmi = self.nmi_level();
        self.control = value;
        self.selected_drive = usize::from(value & 0x03);
        if self.nmi_level() && !was_nmi {
            self.pending_nmi_edge = true;
        }
        self.aim_search();
    }

    fn control_status(&self) -> u8 {
        let mut value = self.control & 0x3f;
        if self.timing.drq {
            value |= 0x40;
        }
        if self.intrq {
            value |= 0x80;
        }
        value
    }

    fn current_status(&self) -> u8 {
        let mut status = self.status;
        match self.status_kind {
            StatusKind::Data => {
                if self.timing.drq {
                    status |= WD_STATUS_DRQ;
                }
            }
            StatusKind::TypeI => {
                if self.head_track() == 0 {
                    status |= WD_STATUS_TRACK_ZERO;
                }
                if self.disks[self.selected_drive].is_some()
                    && self.timing.rotation_us < INDEX_PULSE_US
                {
                    status |= WD_STATUS_INDEX;
                }
            }
        }
        status
    }

    const fn nmi_level(&self) -> bool {
        self.intrq && self.control & LATCH_NMI_ENABLE != 0
    }

    fn raise_intrq(&mut self) {
        let was_nmi = self.nmi_level();
        self.intrq = true;
        if self.nmi_level() && !was_nmi {
            self.pending_nmi_edge = true;
        }
    }

    pub(super) fn take_nmi_edge(&mut self) -> bool {
        std::mem::take(&mut self.pending_nmi_edge)
    }

    pub(super) const fn drq_line(&self) -> bool {
        self.timing.drq
    }
}

/// Where a sector sits on the track. DSKINIT writes them 1, 10, 2, 11 and so on
/// to 9, 18, from the table in the DragonDOS 1.0 ROM at $DDE4.
fn slot_of_sector(sector: u8, sectors_per_track: u8) -> u32 {
    let index = u32::from(sector).saturating_sub(1);
    let first_half = u32::from(sectors_per_track).div_ceil(2);
    if index < first_half {
        index * 2
    } else {
        (index - first_half) * 2 + 1
    }
}

/// The byte, counted from the index hole, where a slot's ID sync begins.
fn id_sync_byte(disk: &DragonDiskImage, slot: u32) -> u32 {
    let room = RAW_TRACK_BYTES as u32 - TRACK_LEAD_BYTES;
    let spacing = (SECTOR_OVERHEAD_BYTES + u32::from(disk.sector_size))
        .min(room / u32::from(disk.sectors_per_track.max(1)));
    TRACK_LEAD_BYTES + slot * spacing + ID_LEAD_BYTES - ID_SYNC_BYTES
}

/// The length byte of an ID field: 0 for 128 bytes, up to 3 for 1,024.
fn length_code(sector_size: u16) -> u8 {
    (sector_size / 128).checked_ilog2().unwrap_or(0) as u8
}

/// CRC-CCITT over the sync bytes, the ID mark and the field.
fn id_field_crc(id: &[u8]) -> u16 {
    [0xa1, 0xa1, 0xa1, 0xfe]
        .iter()
        .chain(id)
        .fold(0xffff, |crc, &byte| {
            (0..8).fold(crc ^ (u16::from(byte) << 8), |crc: u16, _| {
                if crc & 0x8000 == 0 {
                    crc << 1
                } else {
                    (crc << 1) ^ 0x1021
                }
            })
        })
}

/// The command names in saves from before [`DragonDiskTiming`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum SavedCommand {
    None,
    Restore,
    Seek,
    Step,
    ReadSector,
    WriteSector,
    WriteTrack,
    ForceInterrupt,
}

/// The layout the controller has always been saved in. Counts of cycles here
/// are CPU cycles at the SAM's slow rate.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedController {
    status: u8,
    status_kind: StatusKind,
    track: u8,
    sector: u8,
    data: u8,
    command: SavedCommand,
    control: u8,
    selected_drive: usize,
    selected_side: u8,
    sector_buffer: Vec<u8>,
    sector_position: usize,
    drq: bool,
    intrq: bool,
    pending_nmi_edge: bool,
    pending_intrq_cycles: u32,
    pending_drq_cycles: u32,
    index_cycle: u32,
    #[serde(with = "crate::disk_serde::drives")]
    disks: [Option<DragonDiskImage>; DRAGON_DISK_DRIVES],
    write_protected: [bool; DRAGON_DISK_DRIVES],
}

const SLOW_CYCLE_NUMERATOR: u64 = super::SLOW_CPU_MASTER_TICKS * CLOCKS_PER_TICK_NUMERATOR as u64;

/// Controller clocks in a number of slow CPU cycles, and the remainder.
fn clocks_from_cycles(cycles: u32) -> (u32, u32) {
    let scaled = u64::from(cycles) * SLOW_CYCLE_NUMERATOR;
    let denominator = u64::from(CLOCKS_PER_TICK_DENOMINATOR);
    (
        u32::try_from(scaled / denominator).unwrap_or(u32::MAX),
        (scaled % denominator) as u32,
    )
}

impl From<DragonDosController> for SavedController {
    fn from(controller: DragonDosController) -> Self {
        let timing = controller.timing;
        Self {
            status: controller.status,
            status_kind: controller.status_kind,
            track: controller.track,
            sector: controller.sector,
            data: controller.data,
            // A command in progress is saved whole in `DragonDiskTiming`.
            command: SavedCommand::None,
            control: controller.control,
            selected_drive: controller.selected_drive,
            selected_side: controller.selected_side,
            sector_buffer: controller.sector_buffer,
            sector_position: timing.transferred as usize,
            drq: timing.drq,
            intrq: controller.intrq,
            pending_nmi_edge: controller.pending_nmi_edge,
            pending_intrq_cycles: 0,
            pending_drq_cycles: 0,
            index_cycle: u32::try_from(
                (u64::from(timing.rotation_us) * u64::from(CLOCKS_PER_TICK_DENOMINATOR))
                    .div_ceil(SLOW_CYCLE_NUMERATOR),
            )
            .unwrap_or(0),
            disks: controller.disks,
            write_protected: controller.write_protected,
        }
    }
}

impl From<SavedController> for DragonDosController {
    fn from(saved: SavedController) -> Self {
        let (rotation, clock_remainder) = clocks_from_cycles(saved.index_cycle);
        let mut controller = Self {
            status: saved.status & !(WD_STATUS_NOT_READY | WD_STATUS_BUSY),
            status_kind: saved.status_kind,
            track: saved.track,
            sector: saved.sector,
            data: saved.data,
            control: saved.control,
            selected_drive: saved.selected_drive.min(DRAGON_DISK_DRIVES - 1),
            selected_side: saved.selected_side,
            sector_buffer: saved.sector_buffer,
            intrq: saved.intrq,
            pending_nmi_edge: saved.pending_nmi_edge,
            disks: saved.disks,
            write_protected: saved.write_protected,
            timing: DragonDiskTiming {
                rotation_us: rotation % REVOLUTION_US,
                clock_remainder,
                head_track: [None; DRAGON_DISK_DRIVES],
                drq: saved.drq,
                transferred: u32::try_from(saved.sector_position).unwrap_or(u32::MAX),
                ..DragonDiskTiming::new()
            },
        };
        // The status these bits stand for is read from the drive and DRQ now.
        controller.status &= !WD_STATUS_DRQ;
        if controller.status_kind == StatusKind::TypeI {
            controller.status &= !WD_STATUS_TRACK_ZERO;
        }
        controller.resume_saved_command(
            saved.command,
            saved.pending_drq_cycles,
            saved.pending_intrq_cycles,
        );
        controller
    }
}

impl DragonDosController {
    /// Carry on a command that an older save caught in progress.
    ///
    /// Older builds had no search or gap, so a command was always moving data,
    /// or waiting to end. The rest of it runs at the real rate from here.
    fn resume_saved_command(&mut self, command: SavedCommand, drq_cycles: u32, intrq_cycles: u32) {
        let after = |cycles: u32| clocks_from_cycles(cycles).0.max(1);
        let position = self.timing.transferred;
        let moving = self.timing.drq || drq_cycles != 0;
        if !moving && intrq_cycles == 0 {
            return;
        }
        let (code, phase) = match command {
            SavedCommand::None | SavedCommand::ForceInterrupt => return,
            SavedCommand::ReadSector => (0x88, Phase::ReadingSector),
            SavedCommand::WriteSector => (0xa8, Phase::WritingSector),
            SavedCommand::WriteTrack => (0xf0, Phase::WritingTrack),
            SavedCommand::Restore | SavedCommand::Seek | SavedCommand::Step => {
                // The head had already arrived: a Seek with its last step out.
                (0x10, Phase::Stepping)
            }
        };
        self.status |= WD_STATUS_BUSY;
        self.timing.command = code;
        if phase == Phase::Stepping {
            self.data = self.track;
            self.wait(phase, after(intrq_cycles));
            return;
        }
        if !moving {
            self.wait(Phase::EndingRead, after(intrq_cycles));
            return;
        }
        if self.timing.drq {
            self.wait(phase, DOUBLE_DENSITY_BYTE_US);
            if phase == Phase::ReadingSector && !self.deliver_byte() {
                self.wait(Phase::EndingRead, 2 * DOUBLE_DENSITY_BYTE_US);
            }
        } else {
            self.wait(phase, after(drq_cycles));
            if phase != Phase::ReadingSector {
                // The byte just written goes to the disk when DRQ next rises.
                self.timing.transferred = position.saturating_sub(1);
            }
        }
        if phase == Phase::WritingTrack {
            // The track now ends at the index hole, so put the disk where the
            // bytes written so far would leave it, with the hole at the end of a
            // byte. A DRQ just before the hole would reach PIA1 and then find
            // DragonDOS no longer listening for it.
            let written = &self.sector_buffer[..(position as usize).min(self.sector_buffer.len())];
            let crcs = written.iter().filter(|&&byte| byte == 0xf7).count();
            let next_byte = (written.len() + crcs + 2) as u32;
            self.timing.rotation_us = (next_byte * DOUBLE_DENSITY_BYTE_US)
                .min(REVOLUTION_US)
                .saturating_sub(self.timing.timer_us);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE_TWO: u8 = 0x02;
    /// From the index hole to the first data byte of sector 1, in microseconds.
    const FIRST_SECTOR: u32 = (99 + 8 + 3 + 7 + 22 + 12 + 3 + 1 + 1) * 32;
    /// One of DSKINIT's sectors, gaps and all.
    const SECTOR: u32 = (8 + 3 + 7 + 22 + 12 + 3 + 1 + 256 + 2 + 24) * 32;

    /// Each byte says which track, side, sector and offset it came from.
    fn contents(track: u8, side: u8, sector: u8) -> Vec<u8> {
        (0..=255u8)
            .map(|n| n ^ track.wrapping_mul(31) ^ (side << 7) ^ sector.wrapping_mul(5))
            .collect()
    }

    fn controller() -> DragonDosController {
        let mut sectors = Vec::new();
        for track in 0..40 {
            for side in 0..2 {
                for sector in 1..=18 {
                    sectors.extend(contents(track, side, sector));
                }
            }
        }
        let disk = DragonDiskImage::from_parts(40, 2, 18, 256, sectors).expect("test disk");
        let mut controller = DragonDosController::new();
        controller.insert_disk(0, disk).expect("drive 0");
        controller
    }

    fn sector(controller: &DragonDosController, track: u8, number: u8) -> &[u8] {
        let disk = controller.disk_image(0).expect("mounted disk");
        disk.sector(track, 0, number).expect("sector on the disk")
    }

    /// Microseconds until `done`.
    fn until(
        controller: &mut DragonDosController,
        done: impl Fn(&DragonDosController) -> bool,
    ) -> u32 {
        for elapsed in 0..8_000_000 {
            if done(controller) {
                return elapsed;
            }
            controller.advance(1);
        }
        panic!("stuck in {:?}", controller.timing);
    }

    fn until_drq(controller: &mut DragonDosController) -> u32 {
        until(controller, |c| c.timing.drq || c.intrq)
    }

    fn until_intrq(controller: &mut DragonDosController) -> u32 {
        until(controller, |c| c.intrq)
    }

    /// Put the head over a track without waiting for a Seek.
    fn place_head(controller: &mut DragonDosController, track: u8) {
        controller.track = track;
        controller.timing.head_track[0] = Some(track);
    }

    fn read_bytes(controller: &mut DragonDosController) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            until_drq(controller);
            if !controller.timing.drq {
                return bytes;
            }
            bytes.push(controller.read(3));
        }
    }

    #[test]
    fn the_disk_turns_five_times_a_second_exactly() {
        // 14,318,180 master ticks are one second, however they are divided.
        for cycle in [8, 15, 16, 25] {
            let mut controller = controller();
            let mut left = 14_318_180_u64;
            let mut turns = 0;
            let mut before = 0;
            while left != 0 {
                let ticks = left.min(cycle);
                controller.tick(ticks);
                left -= ticks;
                turns += u32::from(controller.timing.rotation_us < before);
                before = controller.timing.rotation_us;
            }
            assert_eq!(
                (
                    turns,
                    controller.timing.rotation_us,
                    controller.timing.clock_remainder
                ),
                (5, 0, 0),
                "{cycle} ticks a cycle"
            );
        }
    }

    #[test]
    fn type_i_status_reports_a_periodic_index_pulse() {
        let mut controller = controller();
        assert_ne!(controller.read(0) & WD_STATUS_INDEX, 0);
        controller.advance(INDEX_PULSE_US);
        assert_eq!(controller.read(0) & WD_STATUS_INDEX, 0);
        controller.advance(REVOLUTION_US - INDEX_PULSE_US - 1);
        assert_eq!(controller.read(0) & WD_STATUS_INDEX, 0);
        controller.advance(1);
        assert_ne!(controller.read(0) & WD_STATUS_INDEX, 0);

        controller.eject_disk(0).expect("drive 0");
        assert_eq!(controller.read(0) & WD_STATUS_INDEX, 0);
    }

    #[test]
    fn a_sector_read_waits_for_its_id_then_runs_at_250_kbit_a_second() {
        let mut controller = controller();
        controller.write(0, 0x80 | SIDE_TWO);
        assert_eq!(controller.read(0), WD_STATUS_BUSY);
        assert_eq!(until_drq(&mut controller), FIRST_SECTOR);
        for (position, expected) in contents(0, 1, 1).into_iter().enumerate() {
            if position != 0 {
                assert_eq!(until_drq(&mut controller), 32, "byte {position}");
            }
            assert_eq!(controller.read(0), WD_STATUS_BUSY | WD_STATUS_DRQ);
            assert_eq!(controller.read(3), expected, "byte {position}");
            assert!(!controller.drq_line());
        }
        assert_eq!(until_intrq(&mut controller), 64);
        assert_eq!(controller.read(0), 0);
        assert!(!controller.intrq, "a status read clears INTRQ");
    }

    #[test]
    fn sectors_come_round_in_dskinits_order() {
        for (slot, number) in [
            1, 10, 2, 11, 3, 12, 4, 13, 5, 14, 6, 15, 7, 16, 8, 17, 9, 18,
        ]
        .into_iter()
        .enumerate()
        {
            let mut controller = controller();
            controller.write(2, number);
            controller.write(0, 0x80);
            assert_eq!(
                until_drq(&mut controller),
                FIRST_SECTOR + slot as u32 * SECTOR,
                "sector {number}"
            );
        }
        // All eighteen, and the lead, fit in a turn.
        const { assert!(FIRST_SECTOR + 18 * SECTOR < REVOLUTION_US) };
    }

    /// A sector that has just gone by is a whole turn away.
    #[test]
    fn a_missed_sector_costs_a_turn() {
        let mut controller = controller();
        controller.write(0, 0x80);
        read_bytes(&mut controller);
        let passed = controller.timing.rotation_us;
        controller.write(0, 0x80);
        assert_eq!(
            until_drq(&mut controller),
            REVOLUTION_US - passed + FIRST_SECTOR
        );
    }

    #[test]
    fn an_unread_byte_is_lost_but_the_read_goes_on() {
        let mut controller = controller();
        controller.write(0, 0x80);
        until_drq(&mut controller);
        controller.advance(31);
        assert_eq!(controller.read(0) & WD_STATUS_LOST_DATA, 0);
        controller.advance(1);
        assert_ne!(controller.read(0) & WD_STATUS_LOST_DATA, 0);
        assert_eq!(controller.read(3), contents(0, 0, 1)[1]);
        assert_eq!(read_bytes(&mut controller), contents(0, 0, 1)[2..]);
        assert_eq!(controller.read(0), WD_STATUS_LOST_DATA);
    }

    #[test]
    fn a_multiple_sector_read_runs_on_until_a_sector_is_missing() {
        let mut controller = controller();
        controller.write(2, 17);
        controller.write(0, 0x90);
        let expected = [contents(0, 0, 17), contents(0, 0, 18)].concat();
        assert_eq!(read_bytes(&mut controller), expected);
        assert_eq!(controller.read(2), 19);
        assert_eq!(controller.read(0), WD_STATUS_RECORD_NOT_FOUND);
    }

    #[test]
    fn a_multiple_sector_command_ends_on_force_interrupt() {
        let mut controller = controller();
        controller.write(0, 0x90);
        for _ in 0..256 {
            until_drq(&mut controller);
            controller.read(3);
        }
        controller.advance(64);
        assert_eq!(controller.read(2), 2);
        assert_eq!(controller.read(0), WD_STATUS_BUSY);
        controller.write(0, 0xd0);
        assert_eq!(controller.read(0) & WD_STATUS_BUSY, 0);
        controller.advance(2 * REVOLUTION_US);
        assert!(!controller.intrq);
        assert!(!controller.drq_line());
    }

    #[test]
    fn a_missing_sector_is_reported_at_the_fifth_index_hole() {
        let mut controller = controller();
        controller.advance(50_000);
        controller.write(2, 19);
        controller.write(0, 0x80);
        assert_eq!(until_intrq(&mut controller), 5 * REVOLUTION_US - 50_000);
        assert_eq!(controller.read(0), WD_STATUS_RECORD_NOT_FOUND);

        // The track register must match the ID field too.
        controller.write(1, 3);
        controller.write(2, 1);
        controller.write(0, 0x80);
        until_intrq(&mut controller);
        assert_eq!(controller.read(0), WD_STATUS_RECORD_NOT_FOUND);
    }

    #[test]
    fn an_empty_drive_leaves_a_read_busy_until_force_interrupt() {
        let mut controller = controller();
        controller.write(8, 1);
        controller.write(0, 0x80);
        controller.advance(20 * REVOLUTION_US);
        assert_eq!(controller.read(0), WD_STATUS_BUSY);
        controller.write(0, 0xd0);
        assert_eq!(controller.read(0), 0);
    }

    #[test]
    fn the_wrong_density_finds_no_sector() {
        let mut controller = controller();
        controller.write(8, LATCH_SINGLE_DENSITY);
        controller.write(0, 0x80);
        until_intrq(&mut controller);
        assert_eq!(controller.read(0), WD_STATUS_RECORD_NOT_FOUND);
    }

    #[test]
    fn a_sector_write_follows_the_data_sheets_gaps() {
        let mut controller = controller();
        controller.write(2, 2);
        controller.write(0, 0xa0);
        let id_end = FIRST_SECTOR + 2 * SECTOR - 39 * 32;
        assert_eq!(until_drq(&mut controller), id_end + 2 * 32);
        controller.write(3, 0xff);
        // DRQ returns when the data mark has gone and the first byte starts.
        assert_eq!(until_drq(&mut controller), 36 * 32);
        for value in (0..=254u8).rev() {
            controller.write(3, value);
            if value != 0 {
                assert_eq!(until_drq(&mut controller), 32);
            }
        }
        let expected: Vec<u8> = (0..=255).rev().collect();
        // The last byte waits for its turn, then two CRC bytes follow it.
        assert_eq!(until_intrq(&mut controller), 32 + 3 * 32 + WRITE_INTRQ_US);
        assert_eq!(controller.read(0), 0);
        assert_eq!(sector(&controller, 0, 2), expected);
        assert_eq!(sector(&controller, 0, 1), contents(0, 0, 1));
    }

    #[test]
    fn a_sector_write_gives_up_if_the_first_byte_is_late() {
        let mut controller = controller();
        controller.write(0, 0xa0);
        until_drq(&mut controller);
        assert_eq!(until_intrq(&mut controller), 8 * 32);
        assert_eq!(controller.read(0), WD_STATUS_LOST_DATA);
        assert_eq!(sector(&controller, 0, 1), contents(0, 0, 1));
    }

    #[test]
    fn a_late_byte_in_a_sector_write_goes_down_as_zero() {
        let mut controller = controller();
        controller.write(0, 0xa0);
        for position in 0..256 {
            until_drq(&mut controller);
            if position == 9 {
                controller.advance(32);
                assert_ne!(controller.read(0) & WD_STATUS_LOST_DATA, 0);
            } else {
                controller.write(3, 0x77);
            }
        }
        controller.write(3, 0x77);
        until_intrq(&mut controller);
        assert_eq!(controller.read(0), WD_STATUS_LOST_DATA);
        let mut expected = [0x77; 256];
        expected[9] = 0;
        assert_eq!(sector(&controller, 0, 1), expected);
    }

    #[test]
    fn a_multiple_sector_write_moves_to_the_next_sector() {
        let mut controller = controller();
        controller.write(2, 17);
        controller.write(0, 0xb0);
        for byte in 0..512u32 {
            until_drq(&mut controller);
            controller.write(3, if byte < 256 { 0x17 } else { 0x18 });
        }
        until_intrq(&mut controller);
        assert_eq!(controller.read(0), WD_STATUS_RECORD_NOT_FOUND);
        assert_eq!(sector(&controller, 0, 17), [0x17; 256]);
        assert_eq!(sector(&controller, 0, 18), [0x18; 256]);
    }

    #[test]
    fn writes_respect_write_protect() {
        for command in [0xa0, 0xf0] {
            let mut controller = controller();
            controller.set_write_protected(0, true).expect("drive 0");
            controller.write(0, command);
            assert_eq!(until_drq(&mut controller), COMMAND_START_US);
            assert!(!controller.drq_line());
            assert_eq!(controller.read(0), WD_STATUS_WRITE_PROTECT);
            assert_eq!(sector(&controller, 0, 1), contents(0, 0, 1));
        }
    }

    /// Feed Write Track from `raw`, then $4E, and return the time it took.
    fn write_track(controller: &mut DragonDosController, raw: &[u8]) -> u32 {
        controller.write(0, 0xf0);
        let mut elapsed = 0;
        let mut raw = raw.iter().copied();
        loop {
            elapsed += until_drq(controller);
            if !controller.timing.drq {
                return elapsed;
            }
            controller.write(3, raw.next().unwrap_or(0x4e));
        }
    }

    fn raw_sector(track: u8, number: u8, fill: u8) -> Vec<u8> {
        [
            &[0xf5, 0xf5, 0xf5, 0xfe, track, 0, number, 1, 0xf7][..],
            &[0x4e; 22],
            &[0; 12],
            &[0xf5, 0xf5, 0xf5, 0xfb],
            &[fill; 256],
            &[0xf7],
        ]
        .concat()
    }

    #[test]
    fn write_track_runs_from_index_to_index_and_keeps_its_sectors() {
        let mut controller = controller();
        place_head(&mut controller, 2);
        controller.advance(120_000);
        let raw = [raw_sector(2, 7, 0x5a), raw_sector(2, 1, 0xa5)].concat();
        assert_eq!(write_track(&mut controller, &raw), 80_000 + REVOLUTION_US);
        assert_eq!(controller.read(0), 0);
        assert_eq!(sector(&controller, 2, 7), [0x5a; 256]);
        assert_eq!(sector(&controller, 2, 1), [0xa5; 256]);
        // The new track has no sector 2. The image can only hold it empty.
        assert_eq!(sector(&controller, 2, 2), [0; 256]);
        assert_eq!(sector(&controller, 1, 2), contents(1, 0, 2));
    }

    /// $F7 takes two byte times, so fewer bytes are asked for.
    #[test]
    fn a_crc_takes_two_bytes_of_the_track() {
        for (crcs, expected) in [(0, RAW_TRACK_BYTES), (36, RAW_TRACK_BYTES - 36)] {
            let mut controller = controller();
            write_track(&mut controller, &vec![0xf7; crcs]);
            assert_eq!(controller.timing.transferred as usize, expected);
        }
    }

    #[test]
    fn write_track_gives_up_if_the_first_byte_is_late() {
        let mut controller = controller();
        controller.write(0, 0xf0);
        assert_eq!(until_drq(&mut controller), COMMAND_START_US);
        assert_eq!(until_intrq(&mut controller), 3 * 32);
        assert_eq!(controller.read(0), WD_STATUS_LOST_DATA);
        assert_eq!(sector(&controller, 0, 1), contents(0, 0, 1));
    }

    #[test]
    fn steps_take_the_time_the_rate_bits_ask_for() {
        for (rate, step) in [(0, 6_000), (1, 12_000), (2, 20_000), (3, 30_000)] {
            let mut controller = controller();
            controller.write(3, 5);
            controller.write(0, 0x10 | rate);
            assert_eq!(
                until_intrq(&mut controller),
                COMMAND_START_US + 5 * step,
                "seek"
            );
            assert_eq!(controller.read(1), 5);
            assert_eq!(controller.read(0) & WD_STATUS_TRACK_ZERO, 0);

            // Step Out, without and then with the track register.
            controller.write(0, 0x60 | rate);
            assert_eq!(until_intrq(&mut controller), COMMAND_START_US + step);
            assert_eq!(controller.read(1), 5);
            controller.write(0, 0x70 | rate);
            until_intrq(&mut controller);
            assert_eq!(controller.read(1), 4);

            // The head is over track 3: three steps, and one period to see TR00.
            controller.write(0, rate);
            assert_eq!(until_intrq(&mut controller), COMMAND_START_US + 4 * step);
            assert_eq!(controller.read(1), 0);
            assert_ne!(controller.read(0) & WD_STATUS_TRACK_ZERO, 0);
        }
    }

    #[test]
    fn a_verify_settles_then_checks_an_id_field() {
        let mut controller = controller();
        controller.write(3, 1);
        controller.write(0, 0x14);
        let time = until_intrq(&mut controller);
        assert!(time > COMMAND_START_US + 6_000 + 30_000);
        // At worst a sync has just begun, and the next sector's ID does.
        assert!(time < COMMAND_START_US + 6_000 + 30_000 + SECTOR + 10 * 32);
        assert_eq!(controller.read(0) & WD_STATUS_RECORD_NOT_FOUND, 0);

        // A track register that disagrees with the disk is a seek error.
        controller.write(1, 9);
        controller.write(3, 10);
        controller.write(0, 0x14);
        until_intrq(&mut controller);
        assert_ne!(controller.read(0) & WD_STATUS_RECORD_NOT_FOUND, 0);
    }

    #[test]
    fn the_e_flag_settles_the_head_before_a_read() {
        let mut controller = controller();
        // Half the time would be enough to catch sector 1 as it comes round. The
        // whole of it ends just after that sector's sync, a turn too early.
        controller.advance(REVOLUTION_US - 30_000 + 3_500);
        controller.write(0, 0x84);
        assert_eq!(
            until_drq(&mut controller),
            30_000 - 3_500 + REVOLUTION_US + FIRST_SECTOR
        );
    }

    #[test]
    fn read_address_returns_the_next_id_field() {
        let mut controller = controller();
        place_head(&mut controller, 2);
        controller.advance(FIRST_SECTOR);
        controller.write(0, 0xc0);
        // CRC-CCITT of A1 A1 A1 FE 02 00 0A 01.
        assert_eq!(read_bytes(&mut controller), [2, 0, 10, 1, 0xcb, 0x9e]);
        assert_eq!(controller.read(0), 0);
        assert_eq!(controller.read(2), 2, "the sector register gets the track");

        // With nothing to find it gives up at the sixth index hole.
        controller.advance(REVOLUTION_US - controller.timing.rotation_us);
        controller.write(8, LATCH_SINGLE_DENSITY);
        controller.write(0, 0xc0);
        assert_eq!(until_intrq(&mut controller), 6 * REVOLUTION_US);
        assert_eq!(controller.read(0), WD_STATUS_RECORD_NOT_FOUND);
    }

    #[test]
    fn a_busy_controller_ignores_other_commands() {
        let mut controller = controller();
        controller.write(0, 0x80);
        controller.advance(1_000);
        controller.write(0, 0x03);
        assert_eq!(read_bytes(&mut controller), contents(0, 0, 1));
    }

    #[test]
    fn force_interrupt_conditions() {
        let mut controller = controller();
        controller.write(0, 0xd8);
        controller.read(0);
        assert!(controller.intrq, "I3 holds INTRQ through a status read");
        controller.write(0, 0xd0);
        assert!(!controller.intrq);

        controller.advance(1_000);
        controller.write(0, 0xd4);
        assert_eq!(until_intrq(&mut controller), REVOLUTION_US - 1_000);
        controller.read(0);
        assert_eq!(until_intrq(&mut controller), REVOLUTION_US);
    }

    #[test]
    fn nmi_follows_intrq_and_the_latch_bit() {
        let mut controller = controller();
        controller.write(2, 19);
        controller.write(0, 0x80);
        until_intrq(&mut controller);
        assert!(!controller.take_nmi_edge());
        controller.write(8, LATCH_NMI_ENABLE);
        assert!(controller.take_nmi_edge(), "enabled while INTRQ is high");
        controller.write(8, LATCH_NMI_ENABLE);
        assert!(!controller.take_nmi_edge(), "no second edge");
        controller.read(0);
        controller.write(0, 0x03);
        until_intrq(&mut controller);
        assert!(controller.take_nmi_edge());
    }

    /// Older builds moved the head at once, then waited before INTRQ.
    #[test]
    fn an_older_save_partway_through_a_seek_finishes_it() {
        let mut saved = SavedController::from(controller());
        saved.status = WD_STATUS_BUSY;
        saved.command = SavedCommand::Seek;
        saved.track = 20;
        saved.data = 20;
        saved.pending_intrq_cycles = 32;
        let mut controller = DragonDosController::from(saved);
        assert_eq!(controller.read(0) & WD_STATUS_BUSY, WD_STATUS_BUSY);
        assert_eq!(until_intrq(&mut controller), 35);
        assert_eq!(controller.read(1), 20);
        assert_eq!(controller.read(0) & WD_STATUS_BUSY, 0);

        controller.write(0, 0x80);
        assert_eq!(read_bytes(&mut controller), contents(20, 0, 1));
    }

    /// The last DRQ comes a whole byte before the index hole, as it does for a
    /// track written from the start.
    #[test]
    fn an_older_save_partway_through_a_format_ends_on_a_byte() {
        for (drq, pending_drq_cycles) in [(true, 0), (false, 32), (false, 19), (false, 1)] {
            for position in [0, 1, 3_000, 6_249] {
                let mut saved = SavedController::from(controller());
                saved.status = WD_STATUS_BUSY;
                saved.status_kind = StatusKind::Data;
                saved.command = SavedCommand::WriteTrack;
                saved.sector_buffer = vec![0x4e; RAW_TRACK_BYTES];
                saved.sector_position = position;
                saved.drq = drq;
                saved.pending_drq_cycles = pending_drq_cycles;
                let mut controller = DragonDosController::from(saved);
                let mut since_drq = 32;
                while !controller.intrq {
                    if controller.timing.drq {
                        controller.write(3, 0x4e);
                        since_drq = 0;
                    }
                    controller.advance(1);
                    since_drq += 1;
                }
                assert!(since_drq >= 32, "{pending_drq_cycles} at {position}");
                assert_eq!(controller.read(0), 0);
            }
        }
    }
}
