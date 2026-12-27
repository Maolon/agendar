use serde_json::Value;

pub trait Ui: Send + Sync {
    fn show_main(&self);
    fn hide_popover(&self);
    fn focus(&self, focus: &Value);
    fn open_settings(&self, tab: &str);
    fn open_inbox(&self);
    fn emit_changed(&self, event: &Value);
    fn emit_unblock(&self, event: &Value);
    fn emit_health(&self, event: &Value);
    fn emit_update(&self, _event: &Value) {}
    fn emit_upload(&self, _event: &Value) {}
    fn start_notifications(&self) {}
    fn attention(&self, _needs: usize, _working: usize, _projects: usize) {}
}
