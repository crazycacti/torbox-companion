# ADR 001: Automation scheduling and rule execution

Use elapsed intervals through Tokio Cron Scheduler and retain an existing job when its trigger is unchanged. Reconciliation serializes job creation and removal, retries scheduling failures, and exposes degraded health. A scheduled job reloads the stored rule before executing. Manual runs, scheduled runs, edits, and deletes share an account-scoped rule guard.

Torrent rules keep their stored actions and condition values. Usenet cleanup uses the new DeleteUsenet action and explicitly validates the set of supported conditions. Both targets require every condition to match before making an item-scoped request. No SQLite schema migration is needed. Remove rules using DeleteUsenet before downgrading to a version that predates that action.

The configured execution budget covers upstream list and control requests. The log keeps already attempted operations, including timeouts whose upstream outcome may be unknown.

Graceful shutdown blocks new rule operations and gives active operations time to write their audit logs. A container stop grace period should cover the configured execution timeout plus five seconds, up to the application's ten-minute shutdown cap.

Automation tests use a fake TorBox service and local database. Destructive operations use scoped test data.
