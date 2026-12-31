use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::fs;
use std::io::Write;

pub fn handle_create(template: Option<String>, name: Option<String>) -> Result<()> {
    // Interactive mode if no args
    let (template_name, project_name) = match (template, name) {
        (Some(t), Some(n)) => (t, n),
        (Some(t), None) => {
            // Template given, ask for project name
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
        (None, Some(n)) => {
            // Name given, ask for template
            println!("Available templates:");
            println!("  1) vanilla     - Plain JavaScript project");
            println!("  2) typescript  - TypeScript project");
            println!("  3) vite        - Vite + React");
            println!("  4) astro       - Astro.js");
            println!("  5) next        - Next.js");
            println!("  6) express     - Express.js API");
            println!("  7) hono        - Hono web framework");
            print!("Select template (1-7): ");
            std::io::stdout().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let choice = input.trim();
            let template = match choice {
                "1" => "vanilla",
                "2" => "typescript",
                "3" => "vite",
                "4" => "astro",
                "5" => "next",
                "6" => "express",
                "7" => "hono",
                _ => bail!("Invalid template choice"),
            };
            (template.to_string(), n)
        }
        (None, None) => {
            // Fully interactive
            println!("Available templates:");
            println!("  1) vanilla     - Plain JavaScript project");
            println!("  2) typescript  - TypeScript project");
            println!("  3) vite        - Vite + React");
            println!("  4) astro       - Astro.js");
            println!("  5) next        - Next.js");
            println!("  6) express     - Express.js API");
            println!("  7) hono        - Hono web framework");
            print!("Select template (1-7): ");
            std::io::stdout().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let choice = input.trim();
            let template = match choice {
                "1" => "vanilla",
                "2" => "typescript",
                "3" => "vite",
                "4" => "astro",
                "5" => "next",
                "6" => "express",
                "7" => "hono",
                _ => bail!("Invalid template choice"),
            };
            
            print!("Project name: ");
            std::io::stdout().flush()?;
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let name = input.trim().to_string();
            if name.is_empty() {
                bail!("Project name cannot be empty");
            }
            (template.to_string(), name)
        }
    };

    // Create project directory
    let project_path = PathBuf::from(&project_name);
    if project_path.exists() {
        bail!("Directory '{}' already exists", project_name);
    }

    fs::create_dir_all(&project_path)
        .with_context(|| format!("Failed to create directory '{}'", project_name))?;

    // Generate project based on template
    match template_name.as_str() {
        "vanilla" => create_vanilla_project(&project_path)?,
        "typescript" => create_typescript_project(&project_path)?,
        "vite" => create_vite_project(&project_path)?,
        "astro" => create_astro_project(&project_path)?,
        "next" => create_next_project(&project_path)?,
        "express" => create_express_project(&project_path)?,
        "hono" => create_hono_project(&project_path)?,
        _ => bail!("Unknown template: {}", template_name),
    }

    println!("\n✓ Created {} project in '{}'", template_name, project_name);
    println!("\nNext steps:");
    println!("  cd {}", project_name);
    println!("  eno install");
    println!("  eno run dev");

    Ok(())
}

fn create_vanilla_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-vanilla-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "eno src/index.js",
    "start": "eno src/index.js"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // src/index.js
    fs::create_dir(path.join("src"))?;
    let index_js = r#"console.log("Hello from Eno!");

export function greet(name) {
  return `Hello, ${name}!`;
}

if (import.meta.main) {
  console.log(greet("World"));
}
"#;
    fs::write(path.join("src/index.js"), index_js)?;

    // README.md
    let readme = r#"# Eno Vanilla JavaScript Project

## Getting Started

```bash
eno install
eno run dev
```
"#;
    fs::write(path.join("README.md"), readme)?;

    Ok(())
}

fn create_typescript_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-typescript-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "eno src/index.ts",
    "start": "eno src/index.ts"
  },
  "devDependencies": {
    "@types/node": "^22.0.0",
    "typescript": "^5.3.0"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // tsconfig.json
    let tsconfig = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "lib": ["ES2022"],
    "strict": true,
    "esModuleInterop": true,
    "skipLibCheck": true,
    "forceConsistentCasingInFileNames": true
  },
  "include": ["src/**/*"]
}
"#;
    fs::write(path.join("tsconfig.json"), tsconfig)?;

    // src/index.ts
    fs::create_dir(path.join("src"))?;
    let index_ts = r#"console.log("Hello from Eno with TypeScript!");

export function greet(name: string): string {
  return `Hello, ${name}!`;
}

if (import.meta.main) {
  console.log(greet("World"));
}
"#;
    fs::write(path.join("src/index.ts"), index_ts)?;

    // README.md
    let readme = r#"# Eno TypeScript Project

## Getting Started

```bash
eno install
eno run dev
```
"#;
    fs::write(path.join("README.md"), readme)?;

    Ok(())
}

fn create_vite_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-vite-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "vite build",
    "preview": "vite preview"
  },
  "dependencies": {
    "react": "^18.2.0",
    "react-dom": "^18.2.0"
  },
  "devDependencies": {
    "@types/react": "^18.2.0",
    "@types/react-dom": "^18.2.0",
    "@vitejs/plugin-react": "^4.2.0",
    "typescript": "^5.3.0",
    "vite": "^5.0.0"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // vite.config.ts
    let vite_config = r#"import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
});
"#;
    fs::write(path.join("vite.config.ts"), vite_config)?;

    // index.html
    let index_html = r#"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Eno + Vite + React</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>
"#;
    fs::write(path.join("index.html"), index_html)?;

    // src/main.tsx
    fs::create_dir(path.join("src"))?;
    let main_tsx = r#"import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
"#;
    fs::write(path.join("src/main.tsx"), main_tsx)?;

    // src/App.tsx
    let app_tsx = r#"import { useState } from 'react';

function App() {
  const [count, setCount] = useState(0);

  return (
    <div style={{ padding: '2rem', fontFamily: 'sans-serif' }}>
      <h1>Eno + Vite + React</h1>
      <button onClick={() => setCount(count + 1)}>
        Count: {count}
      </button>
    </div>
  );
}

export default App;
"#;
    fs::write(path.join("src/App.tsx"), app_tsx)?;

    Ok(())
}

fn create_astro_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-astro-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "astro dev",
    "build": "astro build",
    "preview": "astro preview"
  },
  "dependencies": {
    "astro": "^4.0.0"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // astro.config.mjs
    let astro_config = r#"import { defineConfig } from 'astro/config';

export default defineConfig({});
"#;
    fs::write(path.join("astro.config.mjs"), astro_config)?;

    // src/pages/index.astro
    fs::create_dir_all(path.join("src/pages"))?;
    let index_astro = r#"---
const title = "Welcome to Eno + Astro";
---
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width" />
    <title>{title}</title>
  </head>
  <body>
    <h1>{title}</h1>
    <p>Start building with Eno runtime!</p>
  </body>
</html>
"#;
    fs::write(path.join("src/pages/index.astro"), index_astro)?;

    Ok(())
}

fn create_next_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-next-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "next dev",
    "build": "next build",
    "start": "next start"
  },
  "dependencies": {
    "next": "^14.0.0",
    "react": "^18.2.0",
    "react-dom": "^18.2.0"
  },
  "devDependencies": {
    "@types/node": "^22.0.0",
    "@types/react": "^18.2.0",
    "typescript": "^5.3.0"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // app/page.tsx
    fs::create_dir_all(path.join("app"))?;
    let page_tsx = r#"export default function Home() {
  return (
    <main style={{ padding: '2rem', fontFamily: 'sans-serif' }}>
      <h1>Welcome to Eno + Next.js</h1>
      <p>Start building your application!</p>
    </main>
  );
}
"#;
    fs::write(path.join("app/page.tsx"), page_tsx)?;

    // app/layout.tsx
    let layout_tsx = r#"export const metadata = {
  title: 'Eno + Next.js',
  description: 'Next.js app running on Eno',
};

export default function RootLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return (
    <html lang="en">
      <body>{children}</body>
    </html>
  );
}
"#;
    fs::write(path.join("app/layout.tsx"), layout_tsx)?;

    Ok(())
}

fn create_express_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-express-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "eno src/server.js",
    "start": "eno src/server.js"
  },
  "dependencies": {
    "express": "^4.18.0"
  },
  "devDependencies": {
    "@types/express": "^4.17.0"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // src/server.js
    fs::create_dir(path.join("src"))?;
    let server_js = r#"import express from 'express';

const app = express();
const port = process.env.PORT || 3000;

app.get('/', (req, res) => {
  res.json({ message: 'Hello from Eno + Express!' });
});

app.get('/health', (req, res) => {
  res.json({ status: 'ok', runtime: 'eno' });
});

app.listen(port, () => {
  console.log(`Server listening on http://localhost:${port}`);
});
"#;
    fs::write(path.join("src/server.js"), server_js)?;

    Ok(())
}

fn create_hono_project(path: &Path) -> Result<()> {
    // package.json
    let package_json = r#"{
  "name": "eno-hono-app",
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "eno src/server.ts",
    "start": "eno src/server.ts"
  },
  "dependencies": {
    "hono": "^3.11.0"
  },
  "devDependencies": {
    "typescript": "^5.3.0"
  }
}
"#;
    fs::write(path.join("package.json"), package_json)?;

    // src/server.ts
    fs::create_dir(path.join("src"))?;
    let server_ts = r#"import { Hono } from 'hono';

const app = new Hono();

app.get('/', (c) => {
  return c.json({ message: 'Hello from Eno + Hono!' });
});

app.get('/health', (c) => {
  return c.json({ status: 'ok', runtime: 'eno' });
});

export default app;

// For Eno runtime
const port = Number(process.env.PORT) || 3000;
console.log(`Server listening on http://localhost:${port}`);
"#;
    fs::write(path.join("src/server.ts"), server_ts)?;

    Ok(())
}
