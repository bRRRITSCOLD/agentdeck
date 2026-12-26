# agentdeck

A desktop deck for running coding agents side by side, organised around the code they work on: the repositories you care about and the pull requests open against them.

## Language

### Code

**Repository**:
A GitHub repository that a Workspace links or that one of your Pull requests belongs to. GitHub identifies it, so a rename or transfer leaves it the same Repository; its owner and name are only what it is called now.
_Avoid_: Repo (in UI copy), project

**Unreachable**:
A Repository or Pull request your GitHub sign-in can no longer see. It is kept and marked, not removed.
_Avoid_: Deleted, gone, missing

**Not in a workspace**:
A Repository that no Workspace links, counting only Workspaces that aren't archived.
_Avoid_: Unlinked, orphan, unassigned

**Pull request**:
A GitHub pull request you authored, were asked by name to review, or are assigned. It belongs to exactly one Repository, and GitHub is the only source of its state.
_Avoid_: PR task, task

**Finished**:
A Pull request kept for a short while after it was merged or closed, stopped being yours, or went untouched past the age cutoff.
_Avoid_: Done, stale, archived

### Organising

**Workspace**:
A long-lived area of work, such as one product: the Repositories linked to it, which may be none, and its Panes. It has no folder of its own.
_Avoid_: Project, folder, effort

**Pane**:
A terminal inside a Workspace, running an agent or a shell, in whatever folder it was started or has moved to.
_Avoid_: Tab, session

**Link**:
The tie, made by you, between a Workspace and a Repository. One Repository can be linked to many Workspaces; its Pull requests show in each.
_Avoid_: Attach, assign, match

**Archived**:
A Workspace put away until you bring it back. It keeps its Links and Panes, but counts as linking nothing, so its Repositories read Not in a workspace and their Pull requests alert as if linked nowhere.
_Avoid_: Closed, hidden, deleted

**Muted**:
A Workspace that doesn't alert you. Its Panes stay quiet, and a Pull request stays quiet only when every Workspace linking its Repository is Muted; Archived Workspaces don't count. Only Workspaces are Muted, never a Repository or a single Pull request.
_Avoid_: Silenced, snoozed, hidden

**Suggestion**:
A Repository that one of a Workspace's Panes works in and that the Workspace doesn't link, offered for linking. Nothing is stored except that you said Not now.
_Avoid_: Detected repo, auto-link, match

### Working together

**Agent name**:
What a Pane's agent is called in its Workspace, by you, the canvas and other agents. It stays with the Pane until you change it; the title an agent gives its terminal is something else.
_Avoid_: Title, handle, alias

**Channel**:
A named place in one Workspace where its agents and you post. Each post is kept, and typed into every other member's Pane once that agent is ready.
_Avoid_: Room, group, topic. The number a client attaches a terminal with is a terminal stream, not a Channel.

**Member**:
An agent's Pane that posts to a Channel and receives its posts. You are never a Member, though you can post to any Channel.
_Avoid_: Participant, subscriber

**Listener**:
An agent's Pane that receives a Channel's posts but can't post.
_Avoid_: Observer, read-only member

**Paused**:
A Channel that stopped itself after too many agent posts in a row with none from you: 20, unless the setting says otherwise. It keeps new posts and delivers them once you resume it.
_Avoid_: Muted, blocked, stopped

**Orchestrator**:
An agent marked as leading others, its Workers. The mark changes what the Canvas shows, not how the agent runs.
_Avoid_: Lead, manager, parent, supervisor

**Worker**:
An agent that shares a Channel with an Orchestrator that is a Member of it. An Orchestrator is never another's Worker.
_Avoid_: Child, subagent (what an agent runs inside itself)

### Views

**Canvas**:
A Workspace's side that shows its agents as cards, joined by its Channels.
_Avoid_: Board, graph, home view

**Focus**:
One to three agents' terminals shown in place of the Canvas, until you go back.
_Avoid_: Zoom, full screen

**Pull requests view**:
The one place that lists all your Pull requests, each under its Repository.
_Avoid_: Inbox, all PRs, PR list

**A Workspace's Pull requests**:
The Pull requests in the Repositories a Workspace links: one of the Workspace's sides, beside its Canvas and its Panes.
_Avoid_: PR tab, Tasks & PRs
