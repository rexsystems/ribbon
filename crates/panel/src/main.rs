//! Ribbon panel.

mod activity;
mod api;
mod assistant;
mod auth;
mod cli;
mod config;
mod crypto;
mod db;
mod error;
mod extensions;
mod fractal;
mod jwt;
mod mail;
mod models;
mod permissions;
mod ratelimit;
mod server;
mod services;
mod state;
mod tz;
mod update;
mod web;
mod wings;

fn main() -> anyhow::Result<()> {
    cli::run()
}
