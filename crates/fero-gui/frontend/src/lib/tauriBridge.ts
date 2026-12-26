//! Typed wrappers around Tauri v2 native OS `invoke()` commands.

import { invoke } from "@tauri-apps/api/core";
import type {
  DaemonConnectionInfo,
  FileContentResponse,
  FileTreeNode,
  PermissionProfile,
  ProjectEntry,
} from "./protocol";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function listProjects(): Promise<ProjectEntry[]> {
  if (!isTauriRuntime()) return [];
  return invoke<ProjectEntry[]>("list_projects");
}

export async function pickProjectFolder(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return invoke<string | null>("pick_project_folder");
}

export async function addProject(
  path: string,
  name?: string,
  defaultProfile?: PermissionProfile,
  seedSkills = true,
): Promise<ProjectEntry> {
  return invoke<ProjectEntry>("add_project", {
    path,
    name: name ?? null,
    defaultProfile: defaultProfile ?? null,
    seedSkills,
  });
}

export async function removeProject(nameOrId: string): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>("remove_project", { nameOrId });
}

export async function ensureProjectDaemon(
  projectRoot: string,
  mock = false,
): Promise<DaemonConnectionInfo> {
  return invoke<DaemonConnectionInfo>("ensure_project_daemon", {
    projectRoot,
    mock,
  });
}

export async function stopProjectDaemon(projectRoot: string): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>("stop_project_daemon", { projectRoot });
}

export async function openPathInOs(path: string): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>("open_path_in_os", { path });
}

export async function readProjectTree(projectRoot: string): Promise<FileTreeNode[]> {
  if (!isTauriRuntime()) return [];
  return invoke<FileTreeNode[]>("read_project_tree", { projectRoot });
}

export async function readProjectFile(
  projectRoot: string,
  relativePath: string,
): Promise<FileContentResponse> {
  return invoke<FileContentResponse>("read_project_file", {
    projectRoot,
    relativePath,
  });
}

export async function writeProjectFile(
  projectRoot: string,
  relativePath: string,
  content: string,
): Promise<void> {
  await invoke<void>("write_project_file", {
    projectRoot,
    relativePath,
    content,
  });
}

export async function buildHtmlPreviewBundle(
  projectRoot: string,
  relativeHtmlPath: string,
): Promise<string> {
  return invoke<string>("build_html_preview_bundle", {
    projectRoot,
    relativeHtmlPath,
  });
}
