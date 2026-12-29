mod capture;
mod faces;
mod search;
mod setup;
mod url;

use anytopdf_builtin::ChatDateOrder;
use anytopdf_core::{Profile, SandboxMode};
pub(crate) use capture::{CaptureCommand, ScreenArgs};
use clap::{Parser, Subcommand, builder::TypedValueParser};
pub(crate) use faces::{FacesArgs, FacesCommand};
pub(crate) use search::{ENTRY_KINDS, IndexCommand, SearchArgs};
pub(crate) use setup::{SetupCommand, SetupWhisperArgs};
use std::path::PathBuf;
pub(crate) use url::UrlArgs;

#[derive(Debug, Parser)]
#[command(
    name = "anytopdf",
    version,
    about = "Media and text to searchable PDF",
    arg_required_else_help = true
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
    /// Disable discovery and execution of runtime plugins.
    #[arg(long, global = true)]
    pub(crate) no_plugins: bool,
    /// Maximum duration of each runtime plugin invocation, in seconds.
    #[arg(long, global = true, default_value = "60", value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) plugin_timeout: u64,
    /// Register only these plugin capability kinds (repeatable).
    #[arg(long, global = true, value_parser = ["importer", "source-enricher", "graph-enricher", "unit-enricher", "renderer"])]
    pub(crate) allow_plugin_kind: Vec<String>,
    /// Deny these plugin capability kinds; deny takes precedence.
    #[arg(long, global = true, value_parser = ["importer", "source-enricher", "graph-enricher", "unit-enricher", "renderer"])]
    pub(crate) deny_plugin_kind: Vec<String>,
    /// Confine runtime plugins: off, contain (end every process a plugin starts)
    /// or strict (contain, write only to the job workspace, no network)
    /// [default: off; contain for `queue`].
    #[arg(
        long,
        global = true,
        value_parser = clap::builder::PossibleValuesParser::new(["off", "contain", "strict"])
            .map(|mode| mode.parse::<SandboxMode>().expect("listed sandbox mode"))
    )]
    pub(crate) plugin_sandbox: Option<SandboxMode>,
    /// Extra file or directory a strict-sandboxed plugin may read (repeatable).
    #[arg(long, global = true, value_name = "PATH")]
    pub(crate) plugin_sandbox_allow_read: Vec<PathBuf>,
    /// Read settings from this TOML file instead of the user config file
    /// (repeatable; later files win). Also ANYTOPDF_CONFIG.
    #[arg(long = "config", global = true, value_name = "PATH")]
    pub(crate) config_files: Vec<PathBuf>,
    /// Ignore configuration files; ANYTOPDF_* variables and flags still apply.
    #[arg(long, global = true)]
    pub(crate) no_config: bool,
    /// Override one setting, e.g. --set importer.video.interval=2 (repeatable).
    #[arg(long = "set", global = true, value_name = "KEY=VALUE")]
    pub(crate) set: Vec<String>,
}

/// The full command line: the derived arguments plus one generated flag per
/// built-in option (`--video-interval`, `--ocr-mode`, …) on `convert`.
pub(crate) fn command() -> clap::Command {
    use clap::CommandFactory;
    crate::config::augment(Cli::command())
}

/// Parses a full command line, generated option flags included.
pub(crate) fn try_parse_from<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    use clap::FromArgMatches;
    Cli::from_arg_matches(&command().try_get_matches_from(args)?)
}

impl Cli {
    /// The sandbox level runtime plugins run under. Queued jobs come from folders and
    /// HTTP uploads rather than an operator at a terminal, so `queue` defaults to
    /// `contain`; everything else defaults to `off`.
    pub(crate) fn sandbox_mode(&self) -> SandboxMode {
        self.plugin_sandbox.unwrap_or(match self.command {
            Commands::Queue { .. } => SandboxMode::Contain,
            _ => SandboxMode::Off,
        })
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum Commands {
    /// Convert media and documents into one searchable PDF.
    Convert(Box<ConvertArgs>),
    /// Report which optional runtime providers are available.
    Doctor {
        /// Emit one JSON document on stdout.
        #[arg(long)]
        json: bool,
    },
    /// List discovered runtime plugins and their capabilities.
    Plugins {
        /// Emit one JSON document on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Extract text and provenance from a PDF produced by anytopdf.
    Extract {
        /// PDF file to read.
        pdf: PathBuf,
        /// Emit one JSON document on stdout (extract always does).
        #[arg(long)]
        json: bool,
    },
    /// Answer a question from converted PDFs, citing file, page and time for each passage.
    #[command(after_long_help = crate::ask::HELP_FOOTER)]
    Ask {
        /// PDF produced by anytopdf, or a directory of them.
        source: PathBuf,
        /// The question to answer.
        question: String,
        /// Number of ranked passages to retrieve.
        #[arg(long, default_value = "8", value_parser = clap::value_parser!(u64).range(1..=100))]
        top: u64,
        /// Return the ranked passages only, even when an LLM endpoint is configured.
        #[arg(long)]
        no_llm: bool,
        /// Emit one anytopdf.ask/1 JSON document on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Show what this binary and environment support, and how to enable or add more.
    #[command(after_long_help = crate::environment::HELP_FOOTER)]
    Capabilities {
        /// Emit one JSON document on stdout: exit codes, diagnostic codes, profiles,
        /// OCR modes, importers and schema ids.
        #[arg(long)]
        json: bool,
    },
    /// Watch a mail source and convert each new message into its own PDF.
    #[cfg_attr(not(feature = "imap"), command(hide = true))]
    Watch {
        #[command(subcommand)]
        source: WatchSource,
    },
    /// Detect the format and importer for an input without converting it.
    Probe {
        /// File to inspect.
        input: PathBuf,
        /// Emit one JSON document on stdout (probe always does).
        #[arg(long)]
        json: bool,
    },
    /// Run a folder-backed conversion queue with a watched inbox and signed webhooks.
    Queue {
        #[command(subcommand)]
        command: QueueCommand,
    },
    /// Search every PDF recorded in the search index (by `convert --index` or `index add`).
    Search(Box<SearchArgs>),
    /// Add PDFs to, list or remove them from the cross-file search index.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Serve convert, extract, ask, probe, search and capabilities as MCP tools over stdio.
    Mcp,
    /// Show the effective configuration and where each value came from.
    #[command(after_long_help = crate::config::HELP_FOOTER)]
    Config {
        /// Emit one JSON document on stdout.
        #[arg(long)]
        json: bool,
        /// Print a starter config file holding every built-in default.
        #[arg(long, conflicts_with = "json")]
        defaults: bool,
    },
    /// Reach the print helper from other devices: TLS front, users and discovery.
    #[command(subcommand)]
    Print(PrintCommand),
    /// Record a live source and convert the recording into a searchable PDF.
    #[command(subcommand)]
    Capture(CaptureCommand),
    /// Download and record what optional providers need, such as a Whisper model.
    #[command(subcommand)]
    Setup(SetupCommand),
    /// Manage the local face index: enroll people, name clusters, search by photo.
    Faces(FacesArgs),
}

#[derive(Debug, Subcommand)]
pub(crate) enum PrintCommand {
    /// Accept print jobs from remote clients over TLS and pass them to the local print helper.
    Remote(Box<RemoteArgs>),
    /// Add or change a print user; reads the password from the first line of stdin.
    Passwd {
        /// User name clients sign in with.
        user: String,
        /// Users file (JSON, Argon2id hashes); created if missing.
        #[arg(long)]
        users: PathBuf,
        /// Remove the user instead of setting a password.
        #[arg(long)]
        delete: bool,
    },
    /// Print unicast DNS-SD records that let remote clients discover the printer.
    DnsSd {
        /// DNS domain the records go in, e.g. home.example.
        #[arg(long)]
        domain: String,
        /// Host name clients connect to, e.g. printer.home.example.
        #[arg(long)]
        host: String,
        /// Port of the remote front.
        #[arg(long, default_value_t = anytopdf_print::DEFAULT_PORT)]
        port: u16,
        /// Printer name shown to users.
        #[arg(long, default_value = "anytopdf")]
        name: String,
        /// Also emit A/AAAA records for the host (repeatable).
        #[arg(long = "address")]
        addresses: Vec<std::net::IpAddr>,
        /// Emit one JSON document on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Advertise the printer on the local network over multicast DNS until stopped.
    Advertise {
        /// Port of the remote front.
        #[arg(long, default_value_t = anytopdf_print::DEFAULT_PORT)]
        port: u16,
        /// Printer name shown to users.
        #[arg(long, default_value = "anytopdf")]
        name: String,
        /// Multicast DNS host name for this machine.
        #[arg(long, default_value = "anytopdf.local")]
        host: String,
        /// Addresses to announce (repeatable); every interface when omitted.
        #[arg(long = "address")]
        addresses: Vec<std::net::IpAddr>,
    },
    /// Print the ipps:// URL to add the printer by hand (Windows, Android).
    Url {
        /// Host name or address clients connect to.
        #[arg(long)]
        host: String,
        /// Port of the remote front.
        #[arg(long, default_value_t = anytopdf_print::DEFAULT_PORT)]
        port: u16,
    },
}

#[derive(Debug, clap::Args)]
pub(crate) struct RemoteArgs {
    /// Address to accept clients on: the tailnet or WireGuard address, not 0.0.0.0.
    #[arg(long)]
    pub(crate) listen: std::net::SocketAddr,
    /// Loopback address of the print helper.
    #[arg(long, default_value = "127.0.0.1:8631")]
    pub(crate) upstream: std::net::SocketAddr,
    /// PEM certificate chain, e.g. from `tailscale cert`.
    #[arg(long)]
    pub(crate) tls_cert: PathBuf,
    /// PEM private key for --tls-cert.
    #[arg(long)]
    pub(crate) tls_key: PathBuf,
    /// Users file written by `anytopdf print passwd`; required off loopback.
    #[arg(long)]
    pub(crate) users: Option<PathBuf>,
    /// Admit peers in this CIDR (repeatable); required off loopback.
    #[arg(long)]
    pub(crate) allow: Vec<String>,
    /// Admit only Tailscale peers (100.64.0.0/10 and fd7a:115c:a1e0::/48).
    #[arg(long)]
    pub(crate) allow_tailnet: bool,
    /// Append one JSON line per submitted job (time, peer address, user, job name) to this file.
    #[arg(long)]
    pub(crate) receipts: Option<PathBuf>,
    /// Accept listening on every interface or admitting every peer.
    #[arg(long)]
    pub(crate) allow_public_bind: bool,
    /// Maximum simultaneous client connections.
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u16).range(1..))]
    pub(crate) max_connections: u16,
    /// Close a connection after this many idle seconds.
    #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) idle_timeout: u64,
}

#[derive(Debug, Subcommand)]
pub(crate) enum QueueCommand {
    /// Add a conversion job to a queue directory and print its id.
    Add {
        /// Queue directory (created if missing).
        queue: PathBuf,
        /// Files or directories to convert.
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Convert options after `--`, for example `-- --ocr off --profile share`.
        #[arg(last = true)]
        convert: Vec<String>,
    },
    /// Convert queued jobs and files dropped into the inbox, delivering webhooks.
    Work(QueueWorkArgs),
    /// Accept authenticated HTTP uploads as jobs (loopback unless TLS is set).
    Serve(QueueServeArgs),
    /// List the jobs and webhook deliveries in a queue directory.
    Status {
        /// Queue directory.
        queue: PathBuf,
    },
    /// Print a new webhook signing secret for ANYTOPDF_WEBHOOK_SECRET.
    Secret,
}

#[derive(Debug, clap::Args)]
pub(crate) struct QueueServeArgs {
    /// Queue directory (created if missing).
    pub(crate) queue: PathBuf,
    /// Address to listen on; anything but loopback needs --tls-cert and --tls-key.
    #[arg(long, default_value = "127.0.0.1:8640")]
    pub(crate) listen: std::net::SocketAddr,
    /// PEM certificate chain for HTTPS.
    #[arg(long, requires = "tls_key")]
    pub(crate) tls_cert: Option<PathBuf>,
    /// PEM private key for --tls-cert.
    #[arg(long, requires = "tls_cert")]
    pub(crate) tls_key: Option<PathBuf>,
    /// Accept listening on every interface (0.0.0.0 or ::).
    #[arg(long)]
    pub(crate) allow_public_bind: bool,
    /// Largest accepted upload, in MiB.
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u64).range(1..=65_536))]
    pub(crate) max_upload_mb: u64,
    /// Maximum simultaneous client connections.
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u16).range(1..))]
    pub(crate) max_connections: u16,
    /// Suppress the server log on stderr.
    #[arg(short, long)]
    pub(crate) quiet: bool,
    /// Also answer GET /v1/search from the search index.
    #[arg(long)]
    pub(crate) search: bool,
    /// Index database for --search [default: ANYTOPDF_INDEX, else index.sqlite in the
    /// user data directory].
    #[arg(long, value_name = "PATH", requires = "search")]
    pub(crate) index_db: Option<PathBuf>,
    /// Convert options for uploaded files after `--`, for example `-- --profile share`.
    #[arg(last = true)]
    pub(crate) convert: Vec<String>,
}

#[derive(Debug, clap::Args)]
pub(crate) struct QueueWorkArgs {
    /// Queue directory (created if missing).
    pub(crate) queue: PathBuf,
    /// Exit once the queue and inbox are empty instead of watching.
    #[arg(long)]
    pub(crate) once: bool,
    /// Seconds between inbox scans; a file is claimed once two scans agree on it.
    #[arg(long, default_value_t = 2.0)]
    pub(crate) poll_interval: f64,
    /// Seconds before a running conversion is stopped and its job fails.
    #[arg(long, default_value = "3600", value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) job_timeout: u64,
    /// POST signed job.received, job.completed and job.failed events here (repeatable);
    /// requires ANYTOPDF_WEBHOOK_SECRET.
    #[arg(long)]
    pub(crate) webhook: Vec<String>,
    /// Suppress the worker log on stderr.
    #[arg(short, long)]
    pub(crate) quiet: bool,
    /// Convert options for inbox files after `--`, for example `-- --ocr off`.
    #[arg(last = true)]
    pub(crate) convert: Vec<String>,
}

#[derive(Debug, clap::Args)]
pub(crate) struct ConvertArgs {
    /// Files, directories or http(s) URLs to convert.
    #[arg(required_unless_present = "links")]
    pub(crate) inputs: Vec<PathBuf>,

    /// Replace an existing output; source files are always protected.
    #[arg(long)]
    pub(crate) overwrite: bool,

    /// Fail before publishing output when ingestion or rendering reports warnings;
    /// informational notices are ignored.
    #[arg(long)]
    pub(crate) strict: bool,

    /// Abort without publishing when any input fails (default: skip failing inputs and continue).
    #[arg(long)]
    pub(crate) fail_fast: bool,

    /// Renderer plugin that writes the output: `pdfa` (tagged PDF/A-3a) or `pdf` (printpdf).
    #[arg(long, default_value = "pdfa")]
    pub(crate) renderer: String,

    /// Output PDF path.
    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,

    /// Write one PDF per input into this directory instead of one merged PDF.
    #[arg(long, conflicts_with = "output")]
    pub(crate) output_dir: Option<PathBuf>,

    /// Only convert discovered inputs whose path matches this regular expression.
    #[arg(long)]
    pub(crate) filter: Option<String>,

    /// Include hidden files and directories during discovery.
    #[arg(long)]
    pub(crate) include_hidden: bool,

    /// Only look this many folder levels into directory inputs (1 = only the files
    /// directly inside).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) max_depth: Option<u32>,

    /// Order of files found in directories: path (default) interleaves files and
    /// subfolders by full path; name, modified, created, size and type sort each
    /// folder's files (names compare numbers by value) before its subfolders.
    #[arg(long, value_enum, default_value_t = crate::convert::SortKey::Path)]
    pub(crate) sort: crate::convert::SortKey,

    /// Reverse the --sort order (newest or largest first).
    #[arg(long)]
    pub(crate) sort_reverse: bool,

    /// Put a table of contents at the top of the PDF: one line per folder and file
    /// with its page number, each linking to its page.
    #[arg(long)]
    pub(crate) toc: bool,

    /// Print the source file name and the page number at the top of every page.
    /// Image pages get a strip above the image, so the page itself is not covered.
    #[arg(long)]
    pub(crate) page_header: bool,

    /// Write one PDF per top-level folder of each directory input, plus one named
    /// after the directory for the files directly inside it, into --output-dir
    /// (default: the current directory).
    #[arg(long, conflicts_with = "output")]
    pub(crate) split_top_dirs: bool,

    /// Transcript file to attach to media (repeatable).
    #[arg(long = "transcript")]
    pub(crate) transcripts: Vec<PathBuf>,

    /// Ignore subtitle tracks embedded in video files.
    #[arg(long)]
    pub(crate) no_embedded_subtitles: bool,

    /// Skip extracting URLs, email addresses, domains, app names, dates and times from text.
    #[arg(long)]
    pub(crate) no_entities: bool,

    /// Dominant-colour annotations on images and keyframes (searching "red" finds red frames).
    #[arg(long, action = clap::ArgAction::Set, default_value = "on", value_parser = clap::builder::PossibleValuesParser::new(["on", "off"])
        .map(|s| s == "on"))]
    pub(crate) colors: bool,
    /// How numeric dates in chat exports are read (auto picks day-first unless only month-first fits).
    #[arg(long, default_value = "auto", value_parser = clap::builder::PossibleValuesParser::new(
        ["auto", "dmy", "mdy", "ymd"]
    ).try_map(|s| s.parse::<ChatDateOrder>()))]
    pub(crate) chat_date_order: ChatDateOrder,

    /// Name attachments in chat exports without importing them.
    #[arg(long)]
    pub(crate) no_chat_attachments: bool,

    /// Write the normalized document graph as JSON to this path.
    #[arg(long)]
    pub(crate) dump_graph: Option<PathBuf>,

    /// Output profile: archive keeps provenance detail, share strips local paths.
    #[arg(long, default_value = "archive")]
    pub(crate) profile: Profile,

    /// Omit the provenance page from the PDF.
    #[arg(long)]
    pub(crate) no_provenance_page: bool,

    /// Name detected faces from the local face index and add a "People in …" page per
    /// source; faces that match nobody become `person-N`. Needs a face detection plugin
    /// and anytopdf-plugin-face-id.
    #[arg(long)]
    pub(crate) recognize_faces: bool,

    /// Cosine similarity at or above which a face counts as a known person.
    #[arg(long, default_value_t = anytopdf_faces::recognize::DEFAULT_THRESHOLD, requires = "recognize_faces")]
    pub(crate) face_threshold: f32,

    /// Face index file [default: faces.sqlite in the anytopdf data directory, or
    /// ANYTOPDF_FACE_INDEX].
    #[arg(long, value_name = "PATH", requires = "recognize_faces")]
    pub(crate) face_index: Option<PathBuf>,

    /// Draw labelled boxes for detected regions over image and video-frame pages.
    ///
    /// KINDS is a comma-separated list of objects, faces and ocr, or all; a bare
    /// --draw-boxes draws objects and faces. Face boxes show the matched person's name
    /// when a recognizer supplied one. The source images are never modified.
    #[arg(
        long,
        value_name = "KINDS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "objects,faces",
        value_parser = parse_draw_boxes
    )]
    pub(crate) draw_boxes: Option<String>,

    /// Suppress progress and informational notices on stderr; warnings and errors
    /// still print.
    #[arg(short, long)]
    pub(crate) quiet: bool,

    /// Write NDJSON progress events (schema anytopdf.events/1) to stderr instead of human-readable progress and diagnostics.
    #[arg(long)]
    pub(crate) events: bool,

    /// Emit one JSON document on stdout.
    #[arg(long)]
    pub(crate) json: bool,

    /// Also record the output in the cross-file search index (`anytopdf search`).
    #[arg(long)]
    pub(crate) index: bool,

    /// Index database for --index [default: ANYTOPDF_INDEX, else index.sqlite in the
    /// user data directory].
    #[arg(long, value_name = "PATH", requires = "index")]
    pub(crate) index_db: Option<PathBuf>,

    /// Tag the indexed output with this collection name.
    #[arg(long, requires = "index")]
    pub(crate) collection: Option<String>,

    #[command(flatten)]
    pub(crate) url: UrlArgs,

    /// Start over instead of continuing an interrupted run of the same command.
    ///
    /// By default every finished file and page is saved as the run goes, so running
    /// the same command again after a crash, Ctrl-C or a full disk picks up where it
    /// stopped. The saved work is deleted once the output is written.
    #[arg(long)]
    pub(crate) no_resume: bool,

    /// Folder for page images and saved progress [default: `runs` in the anytopdf
    /// data directory]. Point it at a bigger disk for very large conversions.
    #[arg(long, value_name = "DIR")]
    pub(crate) work_dir: Option<PathBuf>,

    /// Skip the free-disk-space check before the run and the stop when a disk
    /// gets nearly full.
    #[arg(long)]
    pub(crate) no_space_check: bool,

    /// Split each output into volumes of about N pages (`out-001.pdf`, `out-002.pdf`,
    /// ...) so very large folders render with bounded memory. Files are never split
    /// across volumes. Default: one PDF.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) volume_pages: Option<u32>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum WatchSource {
    /// Fetch new messages from an IMAP mailbox and convert each one.
    ///
    /// Each message is saved as a raw `.eml` file and converted by `anytopdf convert`
    /// into `<output-dir>/<mailbox>-<uidvalidity>-<uid>.pdf`, or queued as a job with
    /// --queue; arguments after `--` are passed to convert. Secrets come from
    /// ANYTOPDF_IMAP_PASSWORD, ANYTOPDF_IMAP_OAUTH_TOKEN or a file, never from the
    /// command line.
    Imap(Box<ImapArgs>),
}

#[derive(Debug, clap::Args)]
pub(crate) struct ImapArgs {
    /// IMAP server host name.
    #[arg(long, env = "ANYTOPDF_IMAP_HOST")]
    pub(crate) host: String,

    /// Server port (default 993 for implicit TLS, 143 otherwise).
    #[arg(long, env = "ANYTOPDF_IMAP_PORT")]
    pub(crate) port: Option<u16>,

    /// Connection security: implicit TLS, STARTTLS, or none (loopback hosts only).
    #[arg(long, env = "ANYTOPDF_IMAP_TLS", default_value = "implicit", value_parser = ["implicit", "starttls", "none"])]
    pub(crate) tls: String,

    /// Login user name.
    #[arg(long, env = "ANYTOPDF_IMAP_USER")]
    pub(crate) user: String,

    /// Read the password from this file instead of ANYTOPDF_IMAP_PASSWORD.
    #[arg(long, env = "ANYTOPDF_IMAP_PASSWORD_FILE")]
    pub(crate) password_file: Option<PathBuf>,

    /// Login method: IMAP LOGIN with a password, or SASL XOAUTH2 (Gmail,
    /// Microsoft 365) with an access token.
    #[arg(long, env = "ANYTOPDF_IMAP_AUTH", default_value = "login", value_parser = ["login", "xoauth2"])]
    pub(crate) auth: String,

    /// With --auth xoauth2: read the access token from this file on every connection
    /// instead of ANYTOPDF_IMAP_OAUTH_TOKEN, so a token refresher can update it.
    #[arg(long, env = "ANYTOPDF_IMAP_OAUTH_TOKEN_FILE")]
    pub(crate) oauth_token_file: Option<PathBuf>,

    /// Only convert mail from this address or domain (repeatable), e.g.
    /// scanner@example.com or example.com. Other mail is skipped and left in place.
    #[arg(long)]
    pub(crate) allow_from: Vec<String>,

    /// Also require dmarc=pass in the Authentication-Results header added by this
    /// receiving server, e.g. mx.google.com or outlook.com.
    #[arg(long, value_name = "AUTHSERV_ID")]
    pub(crate) require_dmarc: Option<String>,

    /// Mailbox to watch.
    #[arg(long, env = "ANYTOPDF_IMAP_MAILBOX", default_value = "INBOX")]
    pub(crate) mailbox: String,

    /// Extra IMAP SEARCH criteria, e.g. 'FROM "scanner@example.com"'.
    #[arg(long)]
    pub(crate) search: Option<String>,

    /// PEM file of additional trusted CA certificates (for self-signed servers).
    #[arg(long)]
    pub(crate) ca_file: Option<PathBuf>,

    /// Directory that receives one PDF per message.
    #[arg(long, required_unless_present = "queue")]
    pub(crate) output_dir: Option<PathBuf>,

    /// Hand each message to this `anytopdf queue` directory instead of converting it
    /// here; run `anytopdf queue work` on it to convert.
    #[arg(long, conflicts_with = "output_dir")]
    pub(crate) queue: Option<PathBuf>,

    /// Directory for watcher progress, spooled and failed messages
    /// (default: <output-dir or queue>/.anytopdf-imap). Use one per mailbox.
    #[arg(long)]
    pub(crate) state_dir: Option<PathBuf>,

    /// On first run, also convert messages already in the mailbox.
    #[arg(long)]
    pub(crate) backfill: bool,

    /// Check the mailbox once and exit instead of watching.
    #[arg(long)]
    pub(crate) once: bool,

    /// Seconds between checks (also the IDLE refresh interval).
    #[arg(long, default_value = "60", value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) poll_interval: u64,

    /// Skip messages larger than this many bytes.
    #[arg(long, default_value_t = 50 * 1024 * 1024)]
    pub(crate) max_message_bytes: u64,

    /// Conversion attempts before a message is moved to <state-dir>/failed.
    #[arg(long, default_value = "3", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) max_attempts: u32,

    /// Maximum seconds for one message conversion.
    #[arg(long, default_value = "600", value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) convert_timeout: u64,

    /// Set the \Seen flag on converted messages.
    #[arg(long)]
    pub(crate) mark_seen: bool,

    /// Move converted messages to this mailbox.
    #[arg(long)]
    pub(crate) move_to: Option<String>,

    /// Keep converted messages' .eml files in <state-dir>/spool.
    #[arg(long)]
    pub(crate) keep_eml: bool,

    /// Suppress per-message progress on stderr.
    #[arg(short, long)]
    pub(crate) quiet: bool,

    /// Options passed to each `anytopdf convert` run (after `--`).
    #[arg(last = true)]
    pub(crate) convert_args: Vec<std::ffi::OsString>,
}

fn parse_draw_boxes(value: &str) -> Result<String, String> {
    anytopdf_pdf::parse_box_kinds(value).map(|kinds| anytopdf_pdf::box_kinds_value(&kinds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(args: &[&str]) -> SandboxMode {
        try_parse_from(std::iter::once("anytopdf").chain(args.iter().copied()))
            .unwrap()
            .sandbox_mode()
    }

    #[test]
    fn queue_defaults_to_contain_and_other_commands_to_off() {
        assert_eq!(mode(&["queue", "work", "q"]), SandboxMode::Contain);
        assert_eq!(mode(&["queue", "status", "q"]), SandboxMode::Contain);
        assert_eq!(mode(&["convert", "a.txt"]), SandboxMode::Off);
        assert_eq!(mode(&["plugins"]), SandboxMode::Off);
    }

    #[test]
    fn an_explicit_sandbox_level_overrides_the_queue_default() {
        assert_eq!(
            mode(&["--plugin-sandbox", "off", "queue", "work", "q"]),
            SandboxMode::Off
        );
        assert_eq!(
            mode(&["queue", "work", "q", "--plugin-sandbox", "strict"]),
            SandboxMode::Strict
        );
        assert_eq!(
            mode(&["--plugin-sandbox", "contain", "convert", "a.txt"]),
            SandboxMode::Contain
        );
    }

    fn colors(args: &[&str]) -> bool {
        let cli = Cli::try_parse_from(
            ["anytopdf", "convert", "a.png"]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap();
        match cli.command {
            Commands::Convert(args) => args.colors,
            _ => panic!("expected convert"),
        }
    }

    #[test]
    fn dominant_colors_default_on_and_take_on_or_off() {
        assert!(colors(&[]));
        assert!(!colors(&["--colors", "off"]));
        assert!(colors(&["--colors=on"]));
        assert!(
            Cli::try_parse_from(["anytopdf", "convert", "a.png", "--colors", "maybe"]).is_err()
        );
    }
}
