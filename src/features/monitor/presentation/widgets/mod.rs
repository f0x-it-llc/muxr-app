//! The monitor screens' widget clusters: the host strip, the full-page states, the overflow menu,
//! the card chrome, the overview tiles, the cpu, memory, disks and network cards, the range chips, the process line, list,
//! sheet and table, and the workbench stage's chrome.

mod card;
mod cpu_detail;
mod disks_detail;
mod host_strip;
mod memory_detail;
mod menu;
mod network_detail;
mod overview;
mod process_panel;
mod process_row;
mod process_sheet;
mod process_table;
mod processes;
mod range_chips;
mod states;
mod workbench_stage;

pub use card::{CardHead, key_value, legend_dot, monitor_card, reading, tappable_card};
pub use cpu_detail::{
    CORE_GRID_LABEL, CORES_TITLE, CpuDetail, CpuReadings, HEAT_CORES, MAX_SPARK_CORES,
    MAX_SYSTEM_TEMPERATURES, RANGE_CHIPS, RANGES, SYSTEM_TITLE, USAGE_CHART_LABEL, USAGE_TITLE,
    cpu_detail, span_label, system_facts, usage_split,
};
pub use disks_detail::{
    ACTIVITY_TITLE, DISKS_NOTE, DisksDetail, READING_ROW, VOLUMES_TITLE, WRITING_ROW, by_fullness,
    disk_bar_label, disks_detail,
};
pub use host_strip::{
    HostStrip, branded_identity, cpu_identity, cpu_reading, frequency_label, host_strip,
    uptime_label,
};
pub use memory_detail::{
    LARGEST_ROW, MEMORY_BAR_LABEL, MEMORY_CHART_LABEL, MEMORY_FACTS_TITLE, MemoryDetail,
    MemoryTaps, NO_SWAP, SWAP_ROW, largest_label, largest_process, memory_detail,
    memory_range_series,
};
pub use menu::{MENU_TITLE, PAUSE_LABEL, RESUME_LABEL, menu_body};
pub use network_detail::{
    ADDRESS_ROW, DOWN_LABEL, INTERFACE_ROW, NETWORK_FACTS_TITLE, NETWORK_HISTORY_LABEL,
    NO_NETWORK_TITLE, NetworkDetail, SINCE_BOOT_ROW, TRAFFIC_TITLE, UP_LABEL, network_detail,
    network_range_series,
};
pub use overview::{
    CPU_CARD_LABEL, CPU_CHART_LABEL, CPU_TITLE, DISKS_CARD_LABEL, DISKS_TITLE, MEMORY_CARD_LABEL,
    MEMORY_METER_LABEL, MEMORY_TITLE, NETWORK_CARD_LABEL, NETWORK_CHART_LABEL, NETWORK_TITLE,
    OVERVIEW_ROWS, Overview, OverviewForm, OverviewTaps, PROCESSES_TITLE, TABLET_ROWS,
    TOP_PROCESSES_TITLE, overview, processes_meta,
};
pub use process_panel::{
    BASIC_SIGNALS, COMMAND_HIDDEN, MORE_SIGNALS, OTHER_SIGNALS_LINK, PANEL_CLOSE, PANEL_LABEL,
    PANEL_WIDTH, PAUSE_SIGNAL, PanelTaps, ProcessPanel, SEND_A_SIGNAL, offered, parent_value,
    pinned_line, process_panel,
};
pub use process_row::{
    CPU_HEADING, MEM_HEADING, PROCESS_HEADING, process_header, process_memory, process_row,
    process_subtitle,
};
pub use process_sheet::{
    EXITED, OTHER_SIGNAL_SET, OTHER_SIGNALS, PROCESS_CHART_LABEL, PROCESS_CHART_TITLE,
    ProcessSheet, READ_ONLY_BADGE, READ_ONLY_NOTE, SIGNAL_HINT, SIGNALS, SheetTaps, confirm_body,
    confirm_title, parent_line, process_sheet, sent_toast, signal_label, signal_name, state_badge,
};
pub use process_table::{
    DETAILS, PID_HEADING, ProcessTable, SELECTED, StageTable, StageTableTaps, TableTaps,
    USER_HEADING, action_meta, column_server_sort, process_table, sort_column, sort_direction,
    sorted_by_user, stage_rows, stage_table,
};
pub use processes::{
    ASCENDING, DESCENDING, FILTER_PLACEHOLDER, NO_MATCHES, ProcessList, ProcessTaps, SORTS,
    processes_identity, processes_view, row_label, sort_chip, sort_marker, sort_name,
};
pub use range_chips::{SelectableView, SelectableWidget, range_chips};
pub use states::{
    DECIDING_TITLE, DISABLED_BODY, DISABLED_TITLE, OFFLINE_TITLE, UNSUPPORTED_TITLE,
    UNVERIFIED_RETRY, UNVERIFIED_TITLE, deciding_state, dimmed, disabled_state, offline_state,
    placeholder, unsupported_body, unsupported_state, unverified_state,
};
pub use workbench_stage::{
    BACK_BUTTON, ControlTaps, PAUSE_BUTTON, RESUME_BUTTON, STAGE_CPU_TITLE, STAGE_DISKS_TITLE,
    STAGE_MEMORY_TITLE, STAGE_NETWORK_TITLE, STAGE_PROCESSES_TITLE, STAGE_RANGE_LABELS,
    STAGE_RANGES, StageControls, StageStatus, link_label, stage_controls, stage_processes,
    stage_status,
};
