//! Persistent Kanban task board overlay (`Backlog | In Progress | Review | Done`).

#![allow(dead_code)]

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nonius_core::{Task, TaskStatus};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
    Frame,
};

use crate::theme::Theme;

/// Pending action returned by [`BoardView::handle_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardAction {
    None,
    Close,
    Create {
        title: String,
        description: String,
    },
    Update {
        id: String,
        title: String,
        description: String,
    },
    Move {
        id: String,
        status: TaskStatus,
    },
    AssignAgent {
        id: String,
        agent: Option<String>,
    },
    Delete {
        id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BoardPrompt {
    NewTask,
    EditTask { id: String },
    AssignAgent { id: String },
}

/// Interactive four-column Kanban task board state.
#[derive(Clone, Debug)]
pub struct BoardView {
    pub tasks: Vec<Task>,
    pub selected_column: usize,
    pub selected_row: [usize; 4],
    prompt: Option<BoardPrompt>,
    input: String,
}

impl Default for BoardView {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl BoardView {
    pub fn new(tasks: Vec<Task>) -> Self {
        Self {
            tasks,
            selected_column: 0,
            selected_row: [0; 4],
            prompt: None,
            input: String::new(),
        }
    }

    pub fn set_tasks(&mut self, tasks: Vec<Task>) {
        self.tasks = tasks;
        for (col, status) in TaskStatus::ALL.iter().enumerate() {
            let len = self.column_tasks(*status).len();
            if len == 0 {
                self.selected_row[col] = 0;
            } else if self.selected_row[col] >= len {
                self.selected_row[col] = len - 1;
            }
        }
    }

    pub fn column_tasks(&self, status: TaskStatus) -> Vec<&Task> {
        self.tasks.iter().filter(|t| t.status == status).collect()
    }

    pub fn selected_task(&self) -> Option<&Task> {
        let status = TaskStatus::ALL[self.selected_column];
        let items = self.column_tasks(status);
        items.get(self.selected_row[self.selected_column]).copied()
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> BoardAction {
        if let Some(prompt) = self.prompt.clone() {
            return self.handle_prompt_key(prompt, key);
        }

        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) | (KeyCode::Char('q'), KeyModifiers::NONE) => BoardAction::Close,
            (KeyCode::Left, _) | (KeyCode::Char('h'), KeyModifiers::NONE) => {
                if self.selected_column > 0 {
                    self.selected_column -= 1;
                }
                BoardAction::None
            }
            (KeyCode::Right, _) | (KeyCode::Char('l'), KeyModifiers::NONE) => {
                if self.selected_column + 1 < TaskStatus::ALL.len() {
                    self.selected_column += 1;
                }
                BoardAction::None
            }
            (KeyCode::Up, _) | (KeyCode::Char('k'), KeyModifiers::NONE) => {
                let row = &mut self.selected_row[self.selected_column];
                if *row > 0 {
                    *row -= 1;
                }
                BoardAction::None
            }
            (KeyCode::Down, _) | (KeyCode::Char('j'), KeyModifiers::NONE) => {
                let status = TaskStatus::ALL[self.selected_column];
                let len = self.column_tasks(status).len();
                let row = &mut self.selected_row[self.selected_column];
                if *row + 1 < len {
                    *row += 1;
                }
                BoardAction::None
            }
            (KeyCode::Char('['), _) | (KeyCode::Char('H'), _) => {
                if let Some(task) = self.selected_task() {
                    let next = task.status.prev();
                    if next != task.status {
                        let id = task.id.clone();
                        self.selected_column = self.selected_column.saturating_sub(1);
                        return BoardAction::Move { id, status: next };
                    }
                }
                BoardAction::None
            }
            (KeyCode::Char(']'), _) | (KeyCode::Char('L'), _) => {
                if let Some(task) = self.selected_task() {
                    let next = task.status.next();
                    if next != task.status {
                        let id = task.id.clone();
                        if self.selected_column + 1 < TaskStatus::ALL.len() {
                            self.selected_column += 1;
                        }
                        return BoardAction::Move { id, status: next };
                    }
                }
                BoardAction::None
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                self.prompt = Some(BoardPrompt::NewTask);
                self.input.clear();
                BoardAction::None
            }
            (KeyCode::Char('e'), KeyModifiers::NONE) => {
                if let Some((id, title)) = self
                    .selected_task()
                    .map(|t| (t.id.clone(), t.title.clone()))
                {
                    self.input = title;
                    self.prompt = Some(BoardPrompt::EditTask { id });
                }
                BoardAction::None
            }
            (KeyCode::Char('a'), KeyModifiers::NONE) => {
                if let Some((id, agent)) = self
                    .selected_task()
                    .map(|t| (t.id.clone(), t.assigned_agent.clone().unwrap_or_default()))
                {
                    self.input = agent;
                    self.prompt = Some(BoardPrompt::AssignAgent { id });
                }
                BoardAction::None
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                if let Some(task) = self.selected_task() {
                    return BoardAction::Delete {
                        id: task.id.clone(),
                    };
                }
                BoardAction::None
            }
            _ => BoardAction::None,
        }
    }

    fn handle_prompt_key(&mut self, prompt: BoardPrompt, key: KeyEvent) -> BoardAction {
        match key.code {
            KeyCode::Esc => {
                self.prompt = None;
                self.input.clear();
                BoardAction::None
            }
            KeyCode::Enter => {
                let text = self.input.trim().to_owned();
                self.prompt = None;
                self.input.clear();
                match prompt {
                    BoardPrompt::NewTask => {
                        if text.is_empty() {
                            BoardAction::None
                        } else {
                            BoardAction::Create {
                                title: text,
                                description: String::new(),
                            }
                        }
                    }
                    BoardPrompt::EditTask { id } => {
                        if text.is_empty() {
                            BoardAction::None
                        } else {
                            let description = self
                                .tasks
                                .iter()
                                .find(|t| t.id == id)
                                .map(|t| t.description.clone())
                                .unwrap_or_default();
                            BoardAction::Update {
                                id,
                                title: text,
                                description,
                            }
                        }
                    }
                    BoardPrompt::AssignAgent { id } => BoardAction::AssignAgent {
                        id,
                        agent: if text.is_empty() { None } else { Some(text) },
                    },
                }
            }
            KeyCode::Backspace => {
                self.input.pop();
                BoardAction::None
            }
            KeyCode::Char(c) => {
                self.input.push(c);
                BoardAction::None
            }
            _ => BoardAction::None,
        }
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        frame.render_widget(Clear, area);
        let outer = Block::default()
            .borders(Borders::ALL)
            .title(" Task Board (/board) — h/l col, j/k row, [/] move, n new, e edit, a agent, d del, Esc close ")
            .border_style(theme.border_focused);
        let inner = outer.inner(area);
        frame.render_widget(outer, area);

        let (board_area, prompt_area) = if self.prompt.is_some() && inner.height >= 5 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(3), Constraint::Length(3)])
                .split(inner);
            (chunks[0], Some(chunks[1]))
        } else {
            (inner, None)
        };

        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(25),
                Constraint::Percentage(25),
                Constraint::Percentage(25),
                Constraint::Percentage(25),
            ])
            .split(board_area);

        for (idx, status) in TaskStatus::ALL.iter().enumerate() {
            let is_active_col = idx == self.selected_column;
            let tasks = self.column_tasks(*status);
            let title = format!(" {} ({}) ", status.label(), tasks.len());
            let block = Block::default()
                .borders(Borders::ALL)
                .title(title)
                .border_style(if is_active_col {
                    theme.border_focused.add_modifier(Modifier::BOLD)
                } else {
                    theme.border
                });
            let items: Vec<ListItem<'_>> = tasks
                .iter()
                .enumerate()
                .map(|(row_idx, task)| {
                    let selected = is_active_col && row_idx == self.selected_row[idx];
                    let agent = task
                        .assigned_agent
                        .as_deref()
                        .map(|a| format!(" [@{a}]"))
                        .unwrap_or_default();
                    let style = if selected {
                        theme
                            .title
                            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else {
                        theme.assistant
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(task.title.clone(), style),
                        Span::styled(agent, theme.muted),
                    ]))
                })
                .collect();
            frame.render_widget(List::new(items).block(block), columns[idx]);
        }

        if let (Some(area), Some(prompt)) = (prompt_area, &self.prompt) {
            let label = match prompt {
                BoardPrompt::NewTask => " New task title ",
                BoardPrompt::EditTask { .. } => " Edit task title ",
                BoardPrompt::AssignAgent { .. } => " Assign agent label (blank clears) ",
            };
            let input_block = Block::default()
                .borders(Borders::ALL)
                .title(label)
                .border_style(theme.border_focused);
            frame.render_widget(Paragraph::new(self.input.as_str()).block(input_block), area);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_task(id: &str, title: &str, status: TaskStatus) -> Task {
        Task {
            id: id.into(),
            workspace: "/ws".into(),
            title: title.into(),
            description: String::new(),
            status,
            assigned_agent: None,
            created_at: 0,
            updated_at: 0,
            parent_task_id: None,
            metadata: serde_json::json!({}),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn navigates_columns_and_moves_tasks() {
        let mut board = BoardView::new(vec![
            sample_task("t1", "First", TaskStatus::Backlog),
            sample_task("t2", "Second", TaskStatus::InProgress),
        ]);
        let action = board.handle_key(key(KeyCode::Char(']')));
        assert_eq!(
            action,
            BoardAction::Move {
                id: "t1".into(),
                status: TaskStatus::InProgress,
            }
        );
        assert_eq!(board.selected_column, 1);

        let action = board.handle_key(key(KeyCode::Char('[')));
        assert_eq!(
            action,
            BoardAction::Move {
                id: "t2".into(),
                status: TaskStatus::Backlog,
            }
        );
        assert_eq!(board.selected_column, 0);
    }

    #[test]
    fn creates_and_assigns_agent_via_prompt() {
        let mut board = BoardView::new(vec![sample_task("t1", "Task", TaskStatus::Backlog)]);
        board.handle_key(key(KeyCode::Char('n')));
        for ch in "New card".chars() {
            board.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(
            board.handle_key(key(KeyCode::Enter)),
            BoardAction::Create {
                title: "New card".into(),
                description: String::new(),
            }
        );

        board.handle_key(key(KeyCode::Char('a')));
        for ch in "reviewer".chars() {
            board.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(
            board.handle_key(key(KeyCode::Enter)),
            BoardAction::AssignAgent {
                id: "t1".into(),
                agent: Some("reviewer".into()),
            }
        );
    }
}
