#[derive(Debug, Clone)]
pub struct SlashCommand {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "/dir",
        usage: "/dir <path>",
        description: "Switch target project directory",
    },
    SlashCommand {
        name: "/model",
        usage: "/model [name]",
        description: "Switch LLM model (or list Ollama models)",
    },
    SlashCommand {
        name: "/setup",
        usage: "/setup",
        description: "Configure LLM provider, API key, and model",
    },
    SlashCommand {
        name: "/update",
        usage: "/update",
        description: "Update BOX to the latest version from GitHub",
    },
    SlashCommand {
        name: "/mode",
        usage: "/mode [auto|ask|plan]",
        description: "Switch permission mode (same as Shift+Tab)",
    },
    SlashCommand {
        name: "/inspect",
        usage: "/inspect",
        description: "Run inspect_repo directly on the workspace",
    },
    SlashCommand {
        name: "/ps",
        usage: "/ps",
        description: "Open live container dashboard (Ctrl+P)",
    },
    SlashCommand {
        name: "/k8s",
        usage: "/k8s",
        description: "Open Minikube cluster dashboard",
    },
    SlashCommand {
        name: "/watch",
        usage: "/watch <container>",
        description: "Continuously monitor a container & auto-alert on crash",
    },
    SlashCommand {
        name: "/unwatch",
        usage: "/unwatch",
        description: "Stop watching the current container",
    },
    SlashCommand {
        name: "/status",
        usage: "/status",
        description: "Show workspace, Docker daemon, and LLM config",
    },
    SlashCommand {
        name: "/context",
        usage: "/context",
        description: "Show context window & token usage",
    },
    SlashCommand {
        name: "/compact",
        usage: "/compact [focus]",
        description: "Summarize older turns to free context window space",
    },
    SlashCommand {
        name: "/copy",
        usage: "/copy",
        description: "Copy the latest BOX response to clipboard",
    },
    SlashCommand {
        name: "/new",
        usage: "/new",
        description: "Start a new conversation (saves current session)",
    },
    SlashCommand {
        name: "/resume",
        usage: "/resume [query]",
        description: "Resume a previous conversation",
    },
    SlashCommand {
        name: "/clear",
        usage: "/clear",
        description: "Clear the transcript feed",
    },
    SlashCommand {
        name: "/help",
        usage: "/help",
        description: "Show commands and keyboard shortcuts",
    },
    SlashCommand {
        name: "/exit",
        usage: "/exit",
        description: "Exit BOX",
    },
];

pub fn matching_commands(input: &str) -> Vec<&'static SlashCommand> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('/') || trimmed.contains(' ') || trimmed.contains('\n') {
        return Vec::new();
    }
    let needle = trimmed.to_lowercase();
    SLASH_COMMANDS
        .iter()
        .filter(|cmd| cmd.name.starts_with(&needle))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_dir_and_model() {
        let m = matching_commands("/m");
        let names: Vec<&str> = m.iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["/model", "/mode"]);
    }
}
