use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::process::Command;

pub fn handle_create(template: Option<String>, name: Option<String>) -> Result<()> {
    // eno create should delegate to npm/npx ecosystem
    // This makes it work exactly like npm create/npx create-*
    
    let (template_name, project_name) = match (template, name) {
        (Some(t), Some(n)) => (t, n),
        (Some(t), None) => {
            // Template given, ask for project name  
            use std::io::Write;
            print!("Project name: ");
            std::io::stdout().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let name = input.trim().to_string();
            if name.is_empty() {
                bail!("Project name cannot be empty");
            }
            (t, name)
        }
        _ => {
            // Show help and common templates
            println!("Usage: eno create <template> [name]");
            println!();
            println!("Common templates (uses npm registry):");
            println!("  vite                - npm create vite@latest");
            println!("  astro               - npm create astro@latest");
            println!("  next-app            - npx create-next-app@latest");
            println!("  react-app           - npx create-react-app");
            println!("  vue                 - npm create vue@latest");
            println!("  svelte              - npm create svelte@latest");
            println!();
            println!("Examples:");
            println!("  eno create vite my-app");
            println!("  eno create astro my-site");
            println!("  eno create next-app my-next-app");
            println!();
            println!("Or use any npm create package:");
            println!("  eno create <package>@<version> <name>");
            return Ok(());
        }
    };

    // Map common aliases to npm packages
    let npm_package = match template_name.as_str() {
        "vite" => "create-vite@latest",
        "astro" => "create-astro@latest",
        "next" | "next-app" => "create-next-app@latest",
        "react" | "react-app" => "create-react-app",
        "vue" => "create-vue@latest",
        "svelte" => "create-svelte@latest",
        "remix" => "create-remix@latest",
        "nuxt" => "create-nuxt@latest",
        "express" => "express-generator",
        // If it already looks like a create-* package or has @, use as-is
        other if other.starts_with("create-") || other.contains('@') => other,
        // Otherwise, try create-<template>
        other => &format!("create-{}@latest", other),
    };

    println!("Creating project with {}...", npm_package);
    println!();

    // Use npx to run the create package
    // npx will download and execute the package from npm registry
    let mut cmd = Command::new("npx");
    cmd.arg("--yes") // Auto-confirm package installation
        .arg(npm_package)
        .arg(&project_name);

    // Execute and inherit stdio so user sees progress
    let status = cmd
        .status()
        .context("Failed to execute npx (is Node.js installed?)")?;

    if !status.success() {
        bail!("Package creation failed with exit code: {:?}", status.code());
    }

    println!();
    println!("✓ Project created successfully");
    println!();
    println!("Next steps:");
    println!("  cd {}", project_name);
    println!("  eno install");
    println!("  eno run dev");

    Ok(())
}
