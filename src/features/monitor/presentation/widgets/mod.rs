//! The monitor screens' widget clusters: the host strip, the full-page states, the overflow menu,
//! the card chrome, the overview and cpu cards, the range chips, the process line, list, sheet and
//! table, and the tablet dashboard.

mod card;
mod cpu_detail;
mod dashboard;
mod host_strip;
mod menu;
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
pub use dashboard::{Dashboard, DashboardTaps, dashboard};
pub use host_strip::{
    HostStrip, branded_identity, cpu_identity, cpu_reading, frequency_label, host_strip,
    uptime_label,
};
pub use menu::{MENU_TITLE, PAUSE_LABEL, RESUME_LABEL, menu_body};
pub use overview::{
    ALL_PROCESSES, CORE_HEAT_LABEL, CORE_STRIP_LABEL, CPU_CARD_LABEL, CPU_CHART_LABEL, CPU_TITLE,
    DISKS_TITLE, IO_KEY, LOAD_KEY, MAX_DISK_ROWS, MAX_STRIP_CORES, MEMORY_METER_LABEL,
    MEMORY_TITLE, NETWORK_CHART_LABEL, NETWORK_TITLE, OVERVIEW_ROWS, Overview, OverviewTaps,
    PROCESSES_CARD_LABEL, PROCESSES_TITLE, SWAP_KEY, SWAP_METER_LABEL, cpu_meta, io_line,
    network_totals, overview, processes_meta, volumes_meta,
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
    BACK_BUTTON, HEADER_HEIGHT, HIDE_NAVIGATOR, HeaderTaps, PAUSE_BUTTON, RESUME_BUTTON,
    SHOW_NAVIGATOR, STAGE_CPU_TITLE, STAGE_RANGE_LABELS, STAGE_RANGES, STAGE_TITLE, StageBody,
    StageHeader, TASKS_KEY, link_label, stage_body, stage_cpu_meta, stage_header, tasks_line,
};
