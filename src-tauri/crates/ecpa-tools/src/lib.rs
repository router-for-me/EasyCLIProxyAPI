pub mod agent_skills;
pub mod desktop_theme;
pub mod mcp_servers;

#[cfg(test)]
pub(crate) static TEST_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
