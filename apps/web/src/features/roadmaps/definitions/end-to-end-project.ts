import { defineRoadmap, section, type Roadmap } from "./schema"

/** Original beginner-to-intermediate curriculum. Explicit IDs are persistence contracts.
 * V3 retains IDs for applied steps; retired concept-only entries are no longer listed.
 */
export const projectRoadmap: Roadmap = defineRoadmap({
  id: "end-to-end-project",
  progressId: "devops",
  version: 3,
  kind: "project",
  title: "Build and Deploy",
  description: "Build a small app, put it online, and learn to look after it. One step at a time.",
  sections: [
    section(
      "start",
      "Start here",
      "Choose a small app to build and release.",
      "No operations experience needed. Use the same small app throughout this path.",
      "Sketch a simple notes app and list what it needs to run.",
      [
        [
          "project",
          "Your practice app",
          "A small app gives you one project to follow through the whole path.",
          "Choose one manageable learning project",
        ],
      ],
    ),
    section(
      "setup",
      "Set up your computer",
      "The tools and settings your app needs on your computer.",
      "Work on your own computer or a disposable virtual machine. You do not need a cloud account yet.",
      "Create a project folder and check that your tools run from the terminal.",
      [
        [
          "dependencies",
          "Installing dependencies",
          "Dependencies are the runtimes and packages your app needs.",
          "Install packages your app needs",
        ],
        [
          "environment",
          "Set local variables",
          "Local variables supply the settings your app needs on your computer.",
          "Supply settings for local development",
        ],
      ],
    ),
    section(
      "code",
      "Write and save code",
      "Small programs and a history of your code changes.",
      "Python is a starting option; use a language you already know if you prefer.",
      "Save a working program in a Git repository with a short README.",
      [
        [
          "git",
          "Save your first commit",
          "A first commit records a working version of your app that you can return to.",
          "Record a recoverable code snapshot",
        ],
        [
          "github",
          "Push your code",
          "A remote repository keeps your app changes available for review and deployment.",
          "Back up code for collaboration",
        ],
        [
          "scripts",
          "Add a run script",
          "A run script starts your app with one repeatable command.",
          "Start your app consistently locally",
        ],
        [
          "readme",
          "Writing a README",
          "A README explains what a project does and how to run it.",
          "Explain project setup for others",
        ],
      ],
    ),
    section(
      "app",
      "Build a small app",
      "The server, database and settings behind a working app.",
      "Keep the feature small. An existing starter app is fine if you want to focus on delivery.",
      "Run a local notes app that can save and retrieve a sample note.",
      [
        [
          "http",
          "Add an API route",
          "An API route gives your app a way to receive a request and return a result.",
          "Receive requests and return results",
        ],
        [
          "database",
          "Save a record",
          "Saving a sample record checks that your app can read and write its database.",
          "Persist data in your database",
        ],
        [
          "settings",
          "Load app settings",
          "Loading settings from configuration keeps your app code reusable across environments.",
          "Separate configuration from application code",
        ],
        [
          "local",
          "Running your app locally",
          "A local run lets you check your app before putting it online.",
          "Check behavior before deploying online",
        ],
      ],
    ),
    section(
      "tests",
      "Test your app",
      "Checks that catch mistakes before a change is shared.",
      "Start with a few useful checks. You do not need to test every possible situation at once.",
      "Add a check that catches a broken change and passes after you fix it.",
      [
        [
          "manual",
          "Manual testing",
          "Manual testing checks the app by following a few user actions.",
          "Check behavior through user actions",
        ],
        [
          "unit",
          "Unit tests",
          "A unit test checks one small piece of code in isolation.",
          "Verify individual pieces of code",
        ],
        [
          "integration",
          "Integration tests",
          "An integration test checks that parts of an app work together.",
          "Check connected components work together",
        ],
        [
          "lint",
          "Code checks",
          "Formatters and linters catch common code mistakes before review.",
          "Catch common mistakes before review",
        ],
        [
          "errors",
          "Reading test failures",
          "Test failures provide clues about what broke and where to look.",
          "Find causes behind failing checks",
        ],
      ],
    ),
    section(
      "docker",
      "Package with Docker",
      "A portable package for your app and its dependencies.",
      "Learn one container tool first. Docker packages your app; it does not remove the need to understand it.",
      "Build a Docker image and run your app without relying on your local language setup.",
      [
        [
          "dockerfile",
          "Writing a Dockerfile",
          "A Dockerfile describes how to build an image for your app.",
          "Define repeatable application image builds",
        ],
        [
          "running",
          "Start your app container",
          "Starting the app image checks that its packaged files and settings work together.",
          "Verify your packaged app runs",
        ],
        [
          "storage",
          "Connect ports and storage",
          "A published port exposes your app while a volume keeps its data after a restart.",
          "Expose services and preserve data",
        ],
        [
          "compose",
          "Run app and database",
          "One Compose configuration starts your app and database with matching settings.",
          "Start related services together locally",
        ],
      ],
    ),
    section(
      "checks",
      "Automate checks",
      "Automatic checks and builds for every code change.",
      "Use one simple pipeline. Keep credentials out of logs and give jobs only the access they need.",
      "Create a GitHub Actions workflow that tests your app on a pull request.",
      [
        [
          "actions",
          "Create a workflow",
          "A repository workflow runs your app checks when a code change is submitted.",
          "Automate checks on code changes",
        ],
        [
          "tests",
          "Run tests automatically",
          "Automatic tests check changes in a clean, repeatable environment.",
          "Catch regressions on every change",
        ],
        [
          "build",
          "Build automatically",
          "An automatic build produces a versioned app or container image.",
          "Produce deployable output without intervention",
        ],
        [
          "artifacts",
          "Save your build",
          "A saved build lets deployment use the same output that passed its checks.",
          "Preserve verified output for deployment",
        ],
      ],
    ),
    section(
      "deploy",
      "Put your app online",
      "A place to host your app and a way for people to reach it.",
      "Start with one host or managed platform. Check pricing first and remove practice resources afterward.",
      "Deploy a small test version, or rehearse the same steps on a local virtual machine.",
      [
        [
          "hosting",
          "Choosing a host",
          "A host provides the compute and network access your app needs online.",
          "Choose where your app runs",
        ],
        [
          "ssh",
          "Connect to your host",
          "An authenticated server connection lets you inspect and deploy your app.",
          "Access your deployment machine securely",
        ],
        [
          "dns",
          "Point your domain",
          "A DNS record sends visitors using your domain name to your app host.",
          "Connect your domain to hosting",
        ],
        [
          "https",
          "Enable HTTPS",
          "A valid certificate gives your deployed app an encrypted browser connection.",
          "Encrypt connections to your app",
        ],
        [
          "first",
          "Your first deployment",
          "Deployment starts a checked version of your app on a host.",
          "Publish your first working version",
        ],
      ],
    ),
    section(
      "updates",
      "Update your app safely",
      "New releases with a way back if something goes wrong.",
      "Practice on a test deployment, not a real production service. Never paste real secrets into chat.",
      "Release a small change and then practice returning to the previous working version.",
      [
        [
          "pipeline",
          "A deployment pipeline",
          "A deployment pipeline connects checks, a release and a success check.",
          "Connect checks builds and releases",
        ],
        [
          "environments",
          "Separate test and live",
          "Separate settings and data let you check a release before real users see it.",
          "Keep experiments away from users",
        ],
        [
          "settings",
          "Configure your release",
          "Release settings connect a deployed app version to the services it needs.",
          "Supply settings for deployed environments",
        ],
        [
          "secrets",
          "Configure secrets",
          "Protected deployment settings give your app credentials without putting them in code.",
          "Protect credentials outside application code",
        ],
        [
          "rollback",
          "Going back a version",
          "A rollback restores an earlier version, while accounting for any data changes.",
          "Restore a previous working release",
        ],
      ],
    ),
    section(
      "health",
      "Keep your app healthy",
      "Logs and checks that help you notice and fix problems.",
      "Use a few useful signals before adding a large monitoring stack. Check the app from a user's point of view.",
      "Stop a local app on purpose, detect the problem and use its logs to explain what happened.",
      [
        [
          "logs",
          "Read an app error",
          "An error in your app log helps you locate and explain a failed operation.",
          "Find clues when operations fail",
        ],
        [
          "checks",
          "Add a health endpoint",
          "A small endpoint lets a deployment or monitor check whether your app responds.",
          "Expose a simple readiness check",
        ],
        [
          "resources",
          "Check resource usage",
          "Checking your running app shows whether CPU or memory use is becoming a problem.",
          "Spot CPU and memory pressure",
        ],
        [
          "alerts",
          "Add a downtime alert",
          "A downtime alert tells you when your deployed app stops responding.",
          "Get notified when service stops",
        ],
        [
          "debugging",
          "Investigate a failed request",
          "A failed request can be traced through recent changes, app logs and dependencies.",
          "Trace problems from user symptoms",
        ],
      ],
    ),
    section(
      "care",
      "Protect your app and data",
      "Permissions, updates and backups that protect your app.",
      "Use fake records and disposable resources. A backup is useful only if you can restore it.",
      "Back up sample data, restore it elsewhere and make a short maintenance checklist.",
      [
        [
          "access",
          "Restrict app access",
          "Narrow access rules limit who can change your deployment or read its data.",
          "Limit who can use features",
        ],
        [
          "updates",
          "Keeping software updated",
          "Software updates fix bugs and known security problems.",
          "Apply fixes to reduce vulnerabilities",
        ],
        [
          "backups",
          "Backing up your data",
          "A backup keeps a separate copy of data for recovery.",
          "Preserve recoverable copies of data",
        ],
        [
          "restores",
          "Restoring a backup",
          "A restore checks that saved data can bring an app back to a usable state.",
          "Verify saved data can return",
        ],
        [
          "cost",
          "Watching your costs",
          "Budgets and usage checks help you spot spending and unused resources.",
          "Avoid unexpected infrastructure spending increases",
        ],
      ],
    ),
    section(
      "project",
      "Finish your project",
      "A working app with clear setup and recovery notes.",
      "A small working project is enough. Kubernetes, Terraform and other advanced tools can wait until you need them.",
      "Ask another learner to run your app, release a change and follow your recovery notes.",
      [
        [
          "release",
          "Release your finished app",
          "A release brings your checked code and deployment steps together.",
          "Ship a complete usable project",
        ],
        [
          "recovery",
          "Practice fixing a failure",
          "A failure drill checks that your recovery notes work in a safe test setup.",
          "Rehearse recovery before real incidents",
        ],
        [
          "guide",
          "Write a setup guide",
          "A setup guide explains how to run, update and recover your app.",
          "Make setup repeatable for others",
        ],
        [
          "demo",
          "Share your project",
          "A project demo shows how a change reaches users and stays working.",
          "Present what you have built",
        ],
        [
          "next",
          "Choose what to learn next",
          "The next useful skill depends on the needs of your app.",
          "Plan your next learning goal",
        ],
      ],
    ),
  ],
})

export const projectTopics = projectRoadmap.sections.flatMap((section) => section.topics)
