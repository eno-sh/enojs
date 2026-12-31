use anyhow::{Result, bail};
use eno_console::ColorMode;
use std::io::Write;

/// Run a project scaffolder through Eno's npm-registry package executor.
pub async fn handle_create(
    template: Option<String>,
    name: Option<String>,
    extra_args: Vec<String>,
    color_mode: ColorMode,
) -> Result<()> {
    let Some(template) = template else {
        println!("Usage: eno create <scaffolder> [project-name]");
        println!("Runs the selected create-* package from the configured npm registry via Eno.");
        return Ok(());
    };

    let (package, project_name) = if let Some((alias, version)) = template.split_once('@') {
        if alias.is_empty() || version.is_empty() {
            bail!("Invalid scaffolder specifier '{template}'");
        }
        let package = if alias.starts_with("create-") {
            format!("{alias}@{version}")
        } else {
            format!("create-{alias}@{version}")
        };
        (package, name)
    } else {
        let package = match template.as_str() {
            "vite" => "create-vite".to_string(),
            "astro" => "create-astro".to_string(),
            "next" | "next-app" => "create-next-app".to_string(),
            "react" | "react-app" => "create-react-app".to_string(),
            "vue" => "create-vue".to_string(),
            "svelte" => "create-svelte".to_string(),
            "remix" => "create-remix".to_string(),
            "nuxt" => "create-nuxt".to_string(),
            "expo" | "expo-app" => "create-expo-app".to_string(),
            "express" => "express-generator".to_string(),
            other if other.starts_with("create-") => other.to_string(),
            other => format!("create-{other}"),
        };
        (package, name)
    };

    let project_name = match project_name {
        Some(name) if !name.trim().is_empty() => Some(name),
        Some(_) => bail!("Project name cannot be empty"),
        None => {
            print!("Project name (leave blank for interactive scaffolding): ");
            std::io::stdout().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let input = input.trim().to_string();
            (!input.is_empty()).then_some(input)
        }
    };

    let mut args = project_name.into_iter().collect::<Vec<_>>();
    args.extend(extra_args);
    println!("Creating project with {package} via Eno's npm registry client...");
    crate::npm::cmd_exec(&package, &args, None, color_mode).await
}
