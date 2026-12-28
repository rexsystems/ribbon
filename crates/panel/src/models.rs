//! Row types for Pterodactyl's schema. Generated from migrations/schema.sql, then kept by hand.
#![allow(dead_code)]

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::types::Json;

pub type Ts = Option<DateTime<Utc>>;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ActivityLogSubject {
    pub id: u64,
    pub activity_log_id: u64,
    pub subject_type: String,
    pub subject_id: u64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ActivityLog {
    pub id: u64,
    pub batch: Option<String>,
    pub event: String,
    pub ip: String,
    pub description: Option<String>,
    pub actor_type: Option<String>,
    pub actor_id: Option<u64>,
    pub api_key_id: Option<u32>,
    pub properties: Json<Value>,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Allocation {
    pub id: u32,
    pub node_id: u32,
    pub ip: String,
    pub ip_alias: Option<String>,
    pub port: u32,
    pub server_id: Option<u32>,
    pub notes: Option<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApiKey {
    pub id: u32,
    pub user_id: u32,
    pub key_type: u8,
    pub identifier: Option<String>,
    pub token: String,
    pub allowed_ips: Option<String>,
    pub memo: Option<String>,
    pub last_used_at: Ts,
    pub expires_at: Ts,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub r_servers: u8,
    pub r_nodes: u8,
    pub r_allocations: u8,
    pub r_users: u8,
    pub r_locations: u8,
    pub r_nests: u8,
    pub r_eggs: u8,
    pub r_database_hosts: u8,
    pub r_server_databases: u8,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Backup {
    pub id: u64,
    pub server_id: u32,
    pub uuid: String,
    pub upload_id: Option<String>,
    pub is_successful: bool,
    pub is_locked: u8,
    pub name: String,
    pub ignored_files: String,
    pub disk: String,
    pub checksum: Option<String>,
    pub bytes: u64,
    pub completed_at: Ts,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub deleted_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DatabaseHost {
    pub id: u32,
    pub name: String,
    pub host: String,
    pub port: u32,
    pub username: String,
    pub password: String,
    pub max_databases: Option<u32>,
    pub node_id: Option<u32>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Database {
    pub id: u32,
    pub server_id: u32,
    pub database_host_id: u32,
    pub database: String,
    pub username: String,
    pub remote: String,
    pub password: String,
    pub max_connections: Option<i32>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EggMount {
    pub egg_id: u32,
    pub mount_id: u32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EggVariable {
    pub id: u32,
    pub egg_id: u32,
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub user_viewable: u8,
    pub user_editable: u8,
    pub rules: Option<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Egg {
    pub id: u32,
    pub uuid: String,
    pub nest_id: u32,
    pub author: String,
    pub name: String,
    pub description: Option<String>,
    pub features: Option<Json<Value>>,
    pub docker_images: Option<Json<Value>>,
    pub file_denylist: Option<Json<Value>>,
    pub update_url: Option<String>,
    pub config_files: Option<String>,
    pub config_startup: Option<String>,
    pub config_logs: Option<String>,
    pub config_stop: Option<String>,
    pub config_from: Option<u32>,
    pub startup: Option<String>,
    pub script_container: String,
    pub copy_script_from: Option<u32>,
    pub script_entry: String,
    pub script_is_privileged: bool,
    pub script_install: Option<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub force_outgoing_ip: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Location {
    pub id: u32,
    pub short: String,
    pub long: Option<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MountNode {
    pub node_id: u32,
    pub mount_id: u32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MountServer {
    pub server_id: u32,
    pub mount_id: u32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Mount {
    pub id: u32,
    pub uuid: String,
    pub name: String,
    pub description: Option<String>,
    pub source: String,
    pub target: String,
    pub read_only: u8,
    pub user_mountable: u8,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Nest {
    pub id: u32,
    pub uuid: String,
    pub author: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Node {
    pub id: u32,
    pub uuid: String,
    pub public: u16,
    pub name: String,
    pub description: Option<String>,
    pub location_id: u32,
    pub fqdn: String,
    pub scheme: String,
    pub behind_proxy: bool,
    pub maintenance_mode: bool,
    pub memory: u32,
    pub memory_overallocate: i32,
    pub disk: u32,
    pub disk_overallocate: i32,
    pub upload_size: u32,
    pub daemon_token_id: String,
    pub daemon_token: String,
    #[sqlx(rename = "daemonListen")]
    pub daemon_listen: u16,
    #[sqlx(rename = "daemonSFTP")]
    pub daemon_sftp: u16,
    #[sqlx(rename = "daemonBase")]
    pub daemon_base: String,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RecoveryToken {
    pub id: u64,
    pub user_id: u32,
    pub token: String,
    pub created_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Schedule {
    pub id: u32,
    pub server_id: u32,
    pub name: String,
    pub cron_day_of_week: String,
    pub cron_month: String,
    pub cron_day_of_month: String,
    pub cron_hour: String,
    pub cron_minute: String,
    pub is_active: bool,
    pub is_processing: bool,
    pub only_when_online: u8,
    pub last_run_at: Ts,
    pub next_run_at: Ts,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ServerTransfer {
    pub id: u32,
    pub server_id: u32,
    pub successful: Option<bool>,
    pub old_node: u32,
    pub new_node: u32,
    pub old_allocation: u32,
    pub new_allocation: u32,
    pub old_additional_allocations: Option<String>,
    pub new_additional_allocations: Option<String>,
    pub archived: bool,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ServerVariable {
    pub id: u32,
    pub server_id: Option<u32>,
    pub variable_id: u32,
    pub variable_value: String,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Server {
    pub id: u32,
    pub external_id: Option<String>,
    pub uuid: String,
    #[sqlx(rename = "uuidShort")]
    pub uuid_short: String,
    pub node_id: u32,
    pub name: String,
    pub description: String,
    pub status: Option<String>,
    pub skip_scripts: bool,
    pub owner_id: u32,
    pub memory: u32,
    pub swap: i32,
    pub disk: u32,
    pub io: u32,
    pub cpu: u32,
    pub threads: Option<String>,
    pub oom_disabled: u8,
    pub allocation_id: u32,
    pub nest_id: u32,
    pub egg_id: u32,
    pub startup: String,
    pub image: String,
    pub allocation_limit: Option<u32>,
    pub database_limit: Option<u32>,
    pub backup_limit: u32,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub installed_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Subuser {
    pub id: u32,
    pub user_id: u32,
    pub server_id: u32,
    pub permissions: Option<Json<Value>>,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Task {
    pub id: u32,
    pub schedule_id: u32,
    pub sequence_id: u32,
    pub action: String,
    pub payload: String,
    pub time_offset: u32,
    pub is_queued: bool,
    pub continue_on_failure: u8,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserSshKey {
    pub id: u32,
    pub user_id: u32,
    pub name: String,
    pub fingerprint: String,
    pub public_key: String,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub deleted_at: Ts,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct User {
    pub id: u32,
    pub external_id: Option<String>,
    pub uuid: String,
    pub username: String,
    pub email: String,
    pub name_first: Option<String>,
    pub name_last: Option<String>,
    pub password: String,
    pub remember_token: Option<String>,
    pub language: String,
    pub root_admin: u8,
    pub use_totp: u8,
    pub totp_secret: Option<String>,
    pub totp_authenticated_at: Ts,
    pub gravatar: bool,
    pub created_at: Ts,
    pub updated_at: Ts,
}

