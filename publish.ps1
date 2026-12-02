# Create an empty repository first; run from an extracted clean source directory.
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
if (Test-Path .git) { throw "Existing git repository: inspect before publishing." }
git init -b main
if ($LASTEXITCODE) { throw "git init failed" }
git add -- .gitignore .github Cargo.toml Cargo.lock README.md publish.ps1 src
if ($LASTEXITCODE) { throw "git add failed" }
git diff --cached --stat
$confirm = Read-Host "After reviewing staged files and removing any sensitive data, type PUBLISH"
if ($confirm -ne "PUBLISH") { throw "Cancelled" }
git commit -m "Initial Agent Harbor Console with Radar foundation"
if ($LASTEXITCODE) { throw "Commit failed" }
git remote add origin https://github.com/sdbzd/agent-harbor-console.git
if ($LASTEXITCODE) { throw "Remote setup failed" }
git push -u origin main
if ($LASTEXITCODE) { throw "Push failed; check repository creation and GitHub authentication" }
