//! The monitor screens' widget clusters: the host strip, the full-page states, the overflow menu,
//! the card chrome, the overview cards and the process line.

mod card;
mod host_strip;
mod menu;
mod overview;
mod process_row;
mod states;

pub use card::{CardHead, key_value, legend_dot, monitor_card, reading, tappable_card};
pub use host_strip::{HostStrip, host_strip, uptime_label};
pub use menu::{MENU_TITLE, PAUSE_LABEL, RESUME_LABEL, menu_body};
pub use overview::{
    ALL_PROCESSES, CORE_HEAT_LABEL, CORE_STRIP_LABEL, CPU_CARD_LABEL, CPU_CHART_LABEL, CPU_TITLE,
    DISKS_TITLE, IO_KEY, LOAD_KEY, MAX_DISK_ROWS, MAX_STRIP_CORES, MEMORY_METER_LABEL,
    MEMORY_TITLE, NETWORK_CHART_LABEL, NETWORK_TITLE, OVERVIEW_ROWS, Overview, OverviewTaps,
    PROCESSES_CARD_LABEL, PROCESSES_TITLE, SWAP_KEY, SWAP_METER_LABEL, cpu_meta, io_line,
    network_totals, overview, processes_meta, volumes_meta,
};
pub use process_row::{
    CPU_HEADING, MEM_HEADING, PROCESS_HEADING, process_header, process_memory, process_row,
    process_subtitle,
};
pub use states::{
    DECIDING_TITLE, DISABLED_BODY, DISABLED_TITLE, OFFLINE_TITLE, UNSUPPORTED_TITLE,
    deciding_state, dimmed, disabled_state, offline_state, placeholder, unsupported_body,
    unsupported_state,
};
