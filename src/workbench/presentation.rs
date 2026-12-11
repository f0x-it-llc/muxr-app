//! The live workbench preference the shell and app settings share. The handle lives with the
//! settings feature, which publishes it through its `di`; this module keeps the shell's names.

pub use crate::features::settings::di::{
    WorkbenchPrefsHandle, workbench_prefs, workbench_prefs_handle,
};
