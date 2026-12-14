//! Full-size tool views shown in the main panel instead of the graph.
//! Each view owns its state and runs its git calls on its own worker threads.
mod blame;
mod code;
mod common;
mod conflicts;
mod diff;
mod diffdoc;
pub mod highlight;
mod history;
mod rebase;
mod reflog;
#[cfg(test)]
mod tests;

pub use blame::{BlameView, Goto};
pub use conflicts::ConflictEditor;
pub use diff::{DiffTool, remote_file_url};
pub use history::HistoryView;
pub use rebase::RebaseEditor;
pub use reflog::ReflogView;

pub enum FeatureEvent {
    None,
    /// Return to the graph.
    Close,
    /// The repository was modified; the app should refresh status and graph.
    Changed,
    /// Success / error toast.
    Toast { error: bool, text: String },
    /// Replace this view with another one.
    Open(Box<dyn Feature>),
}

pub trait Feature {
    fn show(&mut self, ui: &mut egui::Ui) -> FeatureEvent;
    /// Called when the repository changed on disk or through the app.
    fn refresh(&mut self) {}
    /// Dropping the view now would lose something the user has done in it.
    /// The app asks before it replaces such a view.
    fn has_unsaved_work(&self) -> bool {
        false
    }
}
