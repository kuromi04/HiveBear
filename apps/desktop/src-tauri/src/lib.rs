mod commands;
mod error;
mod state;
mod validation;

use state::AppState;
use tauri::Manager;
use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();

    let builder = tauri::Builder::default();

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());

    builder
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            // On mobile, use Tauri's app data dir (Android internal storage).
            // On desktop, use the default ProjectDirs-based paths.
            let app_state = if cfg!(target_os = "android") || cfg!(target_os = "ios") {
                let base = app
                    .path()
                    .app_data_dir()
                    .expect("Failed to resolve app data directory");
                hivebear_core::config::paths::AppPaths::set_base_override(base.clone());
                std::env::set_var("HIVEBEAR_HOME", &base);
                std::env::set_var("HIVEBEAR_DATA_DIR", &base);
                let paths = AppState::paths_from_base(base);
                AppState::init_with_paths(paths)
            } else {
                AppState::init()
            };
            // Sync HF_TOKEN env var from stored config
            {
                let config = app_state.config.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(token) = config.cloud.api_keys.get("huggingface") {
                    if !token.is_empty() {
                        std::env::set_var("HF_TOKEN", token);
                    }
                }
            }

            app.manage(app_state);

            // Honor `config.mesh.auto_join` at startup. Previously this flag was
            // only read by the CLI, so the desktop/mobile app registered with the
            // coordinator only after the user pressed "Join" on the Mesh page.
            //
            // This MUST run inside the async runtime: `MeshNode::start_background`
            // calls `tokio::spawn`, which panics when invoked from the synchronous
            // setup thread ("there is no reactor running").
            let auto_join = {
                let state = app.state::<AppState>();
                let config = state.config.lock().unwrap_or_else(|e| e.into_inner());
                config.mesh.enabled
            };
            if auto_join {
                let handle = app.handle().clone();
                let _join = tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    match state.start_mesh() {
                        Ok(()) => tracing::info!("Mesh auto-join started"),
                        Err(e) => tracing::warn!("Mesh auto-join failed: {e}"),
                    }
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                let handle = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    let node = {
                        let mut guard = state.mesh_node.lock().unwrap_or_else(|e| e.into_inner());
                        guard.take()
                    };
                    if let Some(n) = node {
                        let _ = n.stop().await;
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::profile::get_hardware_profile,
            commands::profile::get_recommendations,
            commands::registry::search_models,
            commands::registry::install_model,
            commands::registry::cancel_download,
            commands::registry::list_installed,
            commands::registry::remove_model,
            commands::registry::get_storage_report,
            commands::inference::load_model,
            commands::inference::stream_chat,
            commands::inference::cancel_stream_chat,
            commands::inference::unload_model,
            commands::inference::list_loaded_models,
            commands::agents::list_agents,
            commands::agents::create_and_publish_agent,
            commands::agents::authorize_agent_use,
            commands::agents::charge_agent_karma,
            commands::agents::report_agent,
            commands::agents::delete_my_agent,
            commands::mcp::list_mcp_servers,
            commands::mcp::save_mcp_server,
            commands::mcp::remove_mcp_server,
            commands::mcp::test_mcp_server,
            commands::mcp::connect_cloud_model,
            commands::benchmark::run_benchmark,
            commands::benchmark::share_benchmark,
            commands::benchmark::get_community_benchmarks,
            commands::config::get_config,
            commands::config::save_config,
            commands::mesh::get_mesh_status,
            commands::mesh::get_mesh_config,
            commands::mesh::save_mesh_config,
            commands::mesh::join_mesh,
            commands::mesh::leave_mesh,
            commands::mesh::get_mesh_connection_status,
            commands::mesh::discover_mesh_peers,
            commands::mesh::connect_mesh_peer,
            commands::mesh::get_karma_status,
            commands::mesh::get_karma_devices,
            commands::chat::list_conversations,
            commands::chat::create_conversation,
            commands::chat::get_conversation_messages,
            commands::chat::add_message,
            commands::chat::delete_conversation,
            commands::chat::rename_conversation,
            commands::chat::search_conversations,
            commands::secrets::set_cloud_api_key,
            commands::secrets::get_cloud_api_keys,
            commands::secrets::delete_cloud_api_key,
            commands::secrets::migrate_api_keys_to_keychain,
            commands::secrets::is_keychain_available,
            commands::account::login,
            commands::account::register,
            commands::account::activate_device,
            commands::account::logout,
            commands::account::get_account,
            commands::account::get_usage_summary,
            commands::account::create_checkout,
            commands::account::list_api_keys,
            commands::account::create_api_key,
            commands::account::revoke_api_key,
            commands::device::get_device_status,
            commands::device::can_contribute_to_mesh,
        ])
        .run(tauri::generate_context!())
        .expect("error while running HiveBear");
}
