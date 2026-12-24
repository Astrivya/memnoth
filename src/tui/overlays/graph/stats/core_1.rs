impl Tab {
    const ALL: [Tab; 5] = [
        Tab::Overview,
        Tab::Activity,
        Tab::Memory,
        Tab::Mcp,
        Tab::Sessions,
    ];

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|tab| *tab == self)
            .unwrap_or_default()
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Activity => "Activity",
            Tab::Memory => "Memory",
            Tab::Mcp => "MCP",
            Tab::Sessions => "Sessions",
        }
    }

    fn tagline(self) -> &'static str {
        match self {
            Tab::Overview => "the machine, remembered",
            Tab::Activity => "every day it showed up",
            Tab::Memory => "what it knows, and how fresh",
            Tab::Mcp => "what the tools were asked to do",
            Tab::Sessions => "conversations on disk",
        }
    }
}
