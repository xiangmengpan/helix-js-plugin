use anyhow::{Context, Error, Result};
use helix_loader::VERSION_AND_GIT_HASH;
use helix_term::application::Application;
use helix_term::args::Args;
use helix_term::config::{Config, ConfigLoadError};

fn setup_logging(verbosity: u64) -> Result<()> {
    let level = match verbosity {
        0 => log::LevelFilter::Warn,
        1 => log::LevelFilter::Info,
        2 => log::LevelFilter::Debug,
        _3_or_more => log::LevelFilter::Trace,
    };

    helix_term::logging::init_file(level, &helix_loader::log_file())?;

    // 插件的日志条目转发给 `log` ⇒ 落进 helix.log（`:log-open` 能看）。
    // helix-js 不依赖 `log` crate（依赖方向不变），sink 由宿主在这里装一次。
    helix_js::log::install_sink(|level, target, msg| {
        let tag = format!("js/{target}");
        match level {
            helix_js::log::Level::Error => log::error!(target: "helix_js", "[{tag}] {msg}"),
            helix_js::log::Level::Warn => log::warn!(target: "helix_js", "[{tag}] {msg}"),
            helix_js::log::Level::Info => log::info!(target: "helix_js", "[{tag}] {msg}"),
            helix_js::log::Level::Debug => log::debug!(target: "helix_js", "[{tag}] {msg}"),
        }
    });

    Ok(())
}

fn load_grammar_setup() -> Result<Option<serde_json::Value>> {
    let path = helix_loader::config_dir().join("init.js");
    helix_js::setup::load_init_setup(&path).map_err(Error::msg)
}

fn main() -> Result<()> {
    let exit_code = main_impl()?;
    std::process::exit(exit_code);
}

#[tokio::main]
async fn main_impl() -> Result<i32> {
    let args = Args::parse_args().context("could not parse arguments")?;

    helix_loader::initialize_config_file(args.config_file.clone());
    helix_loader::initialize_log_file(args.log_file.clone());

    // Help has a higher priority and should be handled separately.
    if args.display_help {
        print!(
            "\
{} {}
{}
{}

USAGE:
    hx [FLAGS] [files]...

ARGS:
    <files>...    Set the input file to use, position can also be specified via file[:row[:col]]

FLAGS:
    -h, --help                     Print help information
    --strict                       Bail on error for commands that can fail.
    --tutor                        Load the tutorial
    --health [CATEGORY]            Check for potential errors in editor setup
                                   CATEGORY can be a language or one of 'clipboard', 'languages',
                                   'all-languages' or 'all'. 'languages' is filtered according to
                                   user config, 'all-languages' and 'all' are not. If not specified,
                                   the default is the same as 'all', but with languages filtering.
    -g, --grammar {{fetch|build}}    Fetch or builds tree-sitter grammars listed in languages.toml.
    -c, --config <file>            Specify a file to use for configuration
    -v                             Increase logging verbosity each use for up to 3 times
    --log <file>                   Specify a file to use for logging
                                   (default file: {})
    -V, --version                  Print version information
    --vsplit                       Split all given files vertically into different windows
    --hsplit                       Split all given files horizontally into different windows
    -w, --working-dir <path>       Specify an initial working directory
    +[N]                           Open the first given file at line number N, or the last line, if
                                   N is not specified.
",
            env!("CARGO_PKG_NAME"),
            VERSION_AND_GIT_HASH,
            env!("CARGO_PKG_AUTHORS"),
            env!("CARGO_PKG_DESCRIPTION"),
            helix_loader::default_log_file().display(),
        );
        std::process::exit(0);
    }

    if args.display_version {
        println!("helix {}", VERSION_AND_GIT_HASH);
        std::process::exit(0);
    }

    if args.health {
        if let Err(err) = helix_term::health::print_health(args.health_arg) {
            // Piping to for example `head -10` requires special handling:
            // https://stackoverflow.com/a/65760807/7115678
            if err.kind() != std::io::ErrorKind::BrokenPipe {
                return Err(err.into());
            }
        }

        std::process::exit(0);
    }

    if args.fetch_grammars {
        let setup = load_grammar_setup()?;
        helix_loader::grammar::fetch_grammars_with_setup(setup.as_ref(), args.strict)?;
        return Ok(0);
    }

    if args.build_grammars {
        let setup = load_grammar_setup()?;
        helix_loader::grammar::build_grammars_with_setup(setup.as_ref(), None, args.strict)?;
        return Ok(0);
    }

    setup_logging(args.verbosity).context("failed to initialize logging")?;

    // NOTE: Set the working directory early so the correct configuration is loaded. Be aware that
    // Application::new() depends on this logic so it must be updated if this changes.
    if let Some(path) = &args.working_directory {
        helix_stdx::env::set_current_working_dir(path)?;
    } else if let Some((path, _)) = args.files.first().filter(|p| p.0.is_dir()) {
        // If the first file is a directory, it will be the working directory unless -w was specified
        helix_stdx::env::set_current_working_dir(path)?;
    } else if let Err(err) = std::env::current_dir() {
        eprintln!("Couldn't determine the current working directory: {err}");
        eprintln!("Check that it still exists, or pass an initial directory with `--working-dir`");
        return Ok(1);
    }

    let config = match Config::load_default() {
        Ok(config) => config,
        Err(ConfigLoadError::Error(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            Config::default()
        }
        Err(ConfigLoadError::Error(err)) => return Err(Error::new(err)),
        Err(err @ (ConfigLoadError::BadConfig(_) | ConfigLoadError::InitSetup(_))) => {
            eprintln!("Bad config: {}", err);
            eprintln!("Press <ENTER> to continue with default config");
            use std::io::Read;
            let _ = std::io::stdin().read(&mut []);
            Config::default()
        }
    };

    // 日志文件上限来自 config（`[logging] max-size`）—— logging 先于 config 初始化，
    // 所以这里补一次（`log` 的 logger 只能装一次，上限用全局原子量传递）。
    helix_term::logging::set_max_size(config.logging.max_size);

    // init.js 声明的 grammar 若缺库，后台编译；不阻塞启动，也不拉取未声明的语法。
    helix_loader::grammar::spawn_setup_grammar_install(config.init_language_setup.clone());

    let workspace_trust =
        helix_loader::workspace_trust::WorkspaceTrust::new((&config.editor.workspace_trust).into());

    let lang_loader = helix_core::config::user_lang_loader_with_setup(
        &workspace_trust,
        config.init_language_setup.as_ref(),
    )
    .unwrap_or_else(|err| {
        eprintln!("{}", err);
        eprintln!("Press <ENTER> to continue with default language config");
        use std::io::Read;
        // This waits for an enter press.
        let _ = std::io::stdin().read(&mut []);
        helix_core::config::default_lang_loader()
    });

    // TODO: use the thread local executor to spawn the application task separately from the work pool
    let mut app = Application::new(args, config, lang_loader, workspace_trust)
        .context("unable to start Helix")?;
    let mut events = app.event_stream();

    let exit_code = app.run(&mut events).await?;

    Ok(exit_code)
}
