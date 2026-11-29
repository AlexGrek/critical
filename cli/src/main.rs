mod api;
mod commands;
mod context;

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

/// Output format for get/list commands.
#[derive(Clone, Copy, PartialEq, Default, ValueEnum)]
pub enum OutputFormat {
    /// ASCII table (default, like kubectl)
    #[default]
    Table,
    /// YAML output
    Yaml,
    /// JSON output
    Json,
}

/// cr1t — CLI for Critical project management
#[derive(Parser)]
#[command(name = "cr1t", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Authenticate with a Critical server
    Login {
        /// Server URL (e.g. https://critical.example.com)
        #[arg(long)]
        url: Option<String>,

        /// Username
        #[arg(long, short)]
        user: Option<String>,
    },

    /// Show or switch contexts
    Context {
        #[command(subcommand)]
        action: Option<ContextAction>,
    },

    /// Manage groups
    Groups {
        #[command(subcommand)]
        action: GroupsAction,
    },

    /// Manage users
    Users {
        #[command(subcommand)]
        action: UsersAction,
    },

    /// List resources of a kind, or get a single resource by ID
    Get {
        /// Resource kind — singular or plural (e.g. user, users, group, groups)
        kind: String,

        /// Resource ID (omit to list all)
        id: Option<String>,

        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,

        /// Open interactive fuzzy-select (arrow keys + Enter to choose, type to filter)
        #[arg(short = 'i', long = "interactive")]
        interactive: bool,
    },

    /// Describe a single resource in full YAML (with kind field)
    Describe {
        /// Resource kind — singular or plural (e.g. user, users, group, groups)
        kind: String,

        /// Resource ID
        id: String,
    },

    /// Fetch a resource, open in $EDITOR, and save changes back
    Edit {
        /// Resource kind — singular or plural (e.g. group, user)
        kind: String,

        /// Resource ID
        id: String,
    },

    /// Apply a resource from a file or stdin (create or update)
    Apply {
        /// File to apply. Reads from stdin if not specified.
        #[arg(short = 'f', long = "filename", value_name = "FILE")]
        filename: Option<PathBuf>,
    },

    /// Manage ticket groups (project-scoped issue type schemes)
    TicketGroups {
        #[command(subcommand)]
        action: TicketGroupsAction,
    },

    /// Manage tickets within a project
    Tickets {
        /// Project ID
        #[arg(short, long)]
        project: String,
        #[command(subcommand)]
        action: TicketsAction,
    },

    /// Manage project secrets
    Secrets {
        /// Project ID
        #[arg(short = 'p', long)]
        project: String,
        #[command(subcommand)]
        action: SecretsAction,
    },

    /// Manage pipeline definitions and start runs
    Pipelines {
        /// Project ID
        #[arg(short = 'p', long)]
        project: String,
        #[command(subcommand)]
        action: PipelinesAction,
    },

    /// Inspect, follow and cancel pipeline runs
    Runs {
        /// Project ID
        #[arg(short = 'p', long)]
        project: String,
        #[command(subcommand)]
        action: RunsAction,
    },

    /// Manage project-scoped WebP image attachments
    Images {
        /// Project ID
        #[arg(short = 'p', long)]
        project: String,
        #[command(subcommand)]
        action: ImagesAction,
    },

    /// Manage principal media (avatars and wallpapers)
    Media {
        #[command(subcommand)]
        action: MediaAction,
    },

    /// Debug and introspection commands (requires godmode)
    Debug {
        #[command(subcommand)]
        action: DebugAction,
    },
}

#[derive(Subcommand)]
enum TicketsAction {
    /// List accessible tickets
    List {
        #[arg(short, long, default_value = "table")]
        output: OutputFormat,
        #[arg(short, long)]
        interactive: bool,
    },
    /// Fetch one ticket
    Get {
        id: String,
        #[arg(short, long, default_value = "table")]
        output: OutputFormat,
    },
    /// Export a ticket as an apply-ready YAML document
    Describe { id: String },
    /// Edit a ticket as YAML
    Edit { id: String },
    /// Move a ticket to another status in its workflow
    Transition { id: String, status: String },
    /// Delete a ticket
    Delete { id: String },
}

#[derive(Subcommand)]
enum SecretsAction {
    /// List secret metadata
    List {
        #[arg(short = 'o', long, default_value = "table")]
        output: OutputFormat,
    },
    /// Get one secret's metadata
    Get {
        id: String,
        #[arg(short = 'o', long, default_value = "table")]
        output: OutputFormat,
    },
    /// Describe a secret in YAML
    Describe { id: String },
    /// Delete a secret
    Delete { id: String },
    /// Decrypt a secret and print its values
    ///
    /// Requires permission to read secrets and to start pipeline runs in the project.
    /// YAML output can be edited and passed back to `cr1t apply`.
    Reveal {
        id: String,
        #[arg(short = 'o', long, default_value = "yaml")]
        output: OutputFormat,
        /// Print one bare value (the only one, or the one chosen with --field)
        #[arg(long)]
        raw: bool,
        /// Print one bare value: a source field (value, login, password, a map key…)
        /// or a variable name such as REGISTRY_PASSWORD
        #[arg(short = 'f', long)]
        field: Option<String>,
    },
}

#[derive(Subcommand)]
enum PipelinesAction {
    /// List pipeline definitions
    List {
        #[arg(short = 'o', long, default_value = "table")]
        output: OutputFormat,
    },
    /// Get one pipeline definition
    Get {
        id: String,
        #[arg(short = 'o', long, default_value = "table")]
        output: OutputFormat,
    },
    /// Export a pipeline as an apply-ready YAML document
    Describe { id: String },
    /// Delete a pipeline definition
    Delete { id: String },
    /// Show the steps and pipelines its script defines
    Entries {
        id: String,
        /// Branch to read a repo-sourced script from
        #[arg(long)]
        branch: Option<String>,
        #[arg(short = 'o', long, default_value = "table")]
        output: OutputFormat,
    },
    /// Start a run of a pipeline (or of a single step) and print its run ID
    Run {
        id: String,
        /// Pipeline name (e.g. SHIP) or step function name
        entry: String,
        /// Branch to build; checkout() of the default repository uses it
        #[arg(long)]
        branch: Option<String>,
        /// Stream logs until the run ends; exit non-zero unless it succeeds
        #[arg(short = 'f', long)]
        follow: bool,
    },
}

#[derive(Subcommand)]
enum RunsAction {
    /// List runs
    List {
        #[arg(short = 'o', long, default_value = "table")]
        output: OutputFormat,
    },
    /// Get one run with its steps and calls
    Get {
        id: String,
        #[arg(short = 'o', long, default_value = "yaml")]
        output: OutputFormat,
    },
    /// Print a run's logs
    Logs {
        id: String,
        /// Keep streaming until the run ends; exit non-zero unless it succeeds
        #[arg(short = 'f', long)]
        follow: bool,
    },
    /// Cancel a queued or running run
    Cancel { id: String },
}

#[derive(Subcommand)]
enum ImagesAction {
    /// List uploaded WebP images in the project
    List {
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
    /// Upload an image (JPEG, PNG, or WebP) and convert to WebP derivatives
    Upload {
        /// Path to image file
        file: PathBuf,
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
    /// Download a WebP derivative for a project image
    Download {
        /// Image ULID
        id: String,
        /// Size variant: small (default), preview, large, or thumb
        #[arg(short = 's', long = "size")]
        size: Option<String>,
        /// Output file path
        #[arg(short = 'O', long = "output-file", value_name = "PATH")]
        output_file: PathBuf,
    },
    /// Delete a project image and all its WebP derivatives
    Delete {
        /// Image ULID
        id: String,
    },
}

#[derive(Subcommand)]
enum MediaAction {
    /// Upload an avatar or wallpaper for a principal (users, groups, service_accounts, pipeline_accounts)
    Upload {
        /// Principal kind — singular or plural (e.g. user, users, group, groups, service_account, pipeline_account)
        kind: String,
        /// Principal ID (e.g. u_alice, g_engineering, sa_bot, pa_ci)
        id: String,
        /// Media slot: avatar or wallpaper
        upload_type: String,
        /// Path to image file (JPEG, PNG, or WebP)
        file: PathBuf,
        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
}

#[derive(Subcommand)]
enum TicketGroupsAction {
    /// List ticket groups in a project
    List {
        /// Project ID
        #[arg(short = 'p', long = "project")]
        project: String,
        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
        /// Open interactive fuzzy-select
        #[arg(short = 'i', long = "interactive")]
        interactive: bool,
    },
    /// Get a single ticket group
    Get {
        /// Project ID
        #[arg(short = 'p', long = "project")]
        project: String,
        /// Ticket group ID
        id: String,
        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
    /// Describe a ticket group in full YAML (with kind field)
    Describe {
        /// Project ID
        #[arg(short = 'p', long = "project")]
        project: String,
        /// Ticket group ID
        id: String,
    },
}

#[derive(Subcommand)]
enum DebugAction {
    /// Show recent events from the event log
    Events {
        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
}

#[derive(Subcommand)]
enum ContextAction {
    /// List all contexts
    List,
    /// Switch to a named context
    Use {
        /// Context name to switch to
        name: String,
    },
}

#[derive(Subcommand)]
enum GroupsAction {
    /// List all groups
    List {
        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
    /// Describe a group in full YAML
    Describe {
        /// Group ID
        id: String,
    },
}

#[derive(Subcommand)]
enum UsersAction {
    /// List all users
    List {
        /// Output format
        #[arg(
            short = 'o',
            long = "output",
            value_name = "FORMAT",
            default_value = "table"
        )]
        output: OutputFormat,
    },
    /// Describe a user in full YAML
    Describe {
        /// User ID
        id: String,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Login { url, user } => commands::login::run(url, user).await,
        Commands::Context { action } => match action {
            None | Some(ContextAction::List) => commands::login::run_context(true),
            Some(ContextAction::Use { name }) => commands::login::use_context(&name),
        },
        Commands::Groups { action } => match action {
            GroupsAction::List { output } => commands::gitops::list_groups(output).await,
            GroupsAction::Describe { id } => commands::gitops::describe_group(&id).await,
        },
        Commands::Users { action } => match action {
            UsersAction::List { output } => commands::gitops::list_users(output).await,
            UsersAction::Describe { id } => commands::gitops::describe_user(&id).await,
        },
        Commands::Get {
            kind,
            id,
            output,
            interactive,
        } => match id {
            Some(id) => commands::gitops::get_resource(&kind, &id, output).await,
            None => commands::gitops::list_resources(&kind, output, interactive).await,
        },
        Commands::Describe { kind, id } => commands::gitops::describe_resource(&kind, &id).await,
        Commands::Edit { kind, id } => commands::edit::run(&kind, &id).await,
        Commands::Apply { filename } => commands::apply::run(filename.as_deref()).await,
        Commands::TicketGroups { action } => match action {
            TicketGroupsAction::List {
                project,
                output,
                interactive,
            } => commands::gitops::list_ticket_groups(&project, output, interactive).await,
            TicketGroupsAction::Get {
                project,
                id,
                output,
            } => commands::gitops::get_ticket_group(&project, &id, output).await,
            TicketGroupsAction::Describe { project, id } => {
                commands::gitops::describe_ticket_group(&project, &id).await
            }
        },
        Commands::Tickets { project, action } => match action {
            TicketsAction::List {
                output,
                interactive,
            } => {
                if interactive {
                    commands::gitops::list_scoped_interactive(&project, "tickets").await
                } else {
                    commands::gitops::list_scoped_impl(&project, "tickets", output).await
                }
            }
            TicketsAction::Get { id, output } => {
                commands::gitops::get_scoped_impl(&project, "tickets", &id, output).await
            }
            TicketsAction::Describe { id } => {
                commands::gitops::describe_scoped_impl(&project, "tickets", &id).await
            }
            TicketsAction::Edit { id } => {
                commands::edit::run_scoped(&project, "tickets", &id).await
            }
            TicketsAction::Transition { id, status } => {
                commands::gitops::transition_ticket(&project, &id, &status).await
            }
            TicketsAction::Delete { id } => commands::gitops::delete_ticket(&project, &id).await,
        },
        Commands::Secrets { project, action } => match action {
            SecretsAction::List { output } => {
                commands::gitops::list_scoped_impl(&project, "secrets", output).await
            }
            SecretsAction::Get { id, output } => {
                commands::gitops::get_scoped_impl(&project, "secrets", &id, output).await
            }
            SecretsAction::Describe { id } => {
                commands::gitops::describe_scoped_impl(&project, "secrets", &id).await
            }
            SecretsAction::Reveal { id, output, raw, field } => {
                commands::secrets::reveal(&project, &id, output, raw, field.as_deref()).await
            }
            SecretsAction::Delete { id } => match context::require_current() {
                Ok(ctx) => {
                    api::delete_scoped_object(&ctx.url, &ctx.token, &project, "secrets", &id).await
                }
                Err(error) => Err(error),
            },
        },
        Commands::Pipelines { project, action } => match action {
            PipelinesAction::List { output } => {
                commands::gitops::list_scoped_impl(&project, "pipelines", output).await
            }
            PipelinesAction::Get { id, output } => {
                commands::gitops::get_scoped_impl(&project, "pipelines", &id, output).await
            }
            PipelinesAction::Describe { id } => {
                commands::gitops::describe_scoped_impl(&project, "pipelines", &id).await
            }
            PipelinesAction::Delete { id } => match context::require_current() {
                Ok(ctx) => {
                    api::delete_scoped_object(&ctx.url, &ctx.token, &project, "pipelines", &id).await
                }
                Err(error) => Err(error),
            },
            PipelinesAction::Entries { id, branch, output } => {
                commands::pipelines::entries(&project, &id, branch.as_deref(), output).await
            }
            PipelinesAction::Run { id, entry, branch, follow } => {
                commands::pipelines::run(&project, &id, &entry, branch.as_deref(), follow).await
            }
        },
        Commands::Runs { project, action } => match action {
            RunsAction::List { output } => {
                commands::gitops::list_scoped_impl(&project, "pipeline_runs", output).await
            }
            RunsAction::Get { id, output } => {
                commands::gitops::get_scoped_impl(&project, "pipeline_runs", &id, output).await
            }
            RunsAction::Logs { id, follow } => commands::pipelines::logs(&project, &id, follow).await,
            RunsAction::Cancel { id } => commands::pipelines::cancel(&project, &id).await,
        },
        Commands::Images { project, action } => match action {
            ImagesAction::List { output } => commands::images::list_images(&project, output).await,
            ImagesAction::Upload { file, output } => {
                commands::images::upload_image(&project, &file, output).await
            }
            ImagesAction::Download {
                id,
                size,
                output_file,
            } => {
                commands::images::download_image(&project, &id, size.as_deref(), &output_file).await
            }
            ImagesAction::Delete { id } => commands::images::delete_image(&project, &id).await,
        },
        Commands::Media { action } => match action {
            MediaAction::Upload {
                kind,
                id,
                upload_type,
                file,
                output,
            } => commands::images::upload_media(&kind, &id, &upload_type, &file, output).await,
        },
        Commands::Debug { action } => match action {
            DebugAction::Events { output } => commands::debug::events(output).await,
        },
    };

    if let Err(e) = result {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}
