//! FeroInteraction desktop control and sandboxed browser event reducers.

import type { DaemonEvent } from "../../lib/protocol";
import type {
  BrowserDaemonEvent,
  BrowserStatusResponse,
  InteractionEvent,
  InteractionStatusResponse,
  VoiceEvent,
} from "../../lib/rpcClient";
import { nextEntryId } from "../defaults";
import {
  MAX_BROWSER_CONSOLE_EVENTS,
  MAX_BROWSER_NETWORK_EVENTS,
  type FeroWorkbenchState,
  type InteractionAnnotationEntry,
} from "../types";

export function applyInteractionStatus(
  state: FeroWorkbenchState,
  status: InteractionStatusResponse,
): FeroWorkbenchState {
  return {
    ...state,
    interaction: {
      ...state.interaction,
      enabled: status.enabled,
      mode: status.mode,
      state: status.state,
      holderAgentId: status.holder_agent_id ?? null,
      queuedAgents: status.queued_agents ?? [],
    },
  };
}


export function applyBrowserStatus(
  state: FeroWorkbenchState,
  status: BrowserStatusResponse,
): FeroWorkbenchState {
  return {
    ...state,
    browser: {
      ...state.browser,
      active: status.active,
      url: status.url,
      title: status.title,
      pausedByUser: status.paused_by_user,
      headless: status.headless,
      consoleErrorCount: status.console_error_count,
      networkErrorCount: status.network_error_count,
      viewportWidth:
        status.viewport_width > 0 ? status.viewport_width : state.browser.viewportWidth,
      viewportHeight:
        status.viewport_height > 0 ? status.viewport_height : state.browser.viewportHeight,
      binaryPath: status.binary_path ?? state.browser.binaryPath,
      frame: status.active ? state.browser.frame : null,
    },
  };
}

export function clearBrowserConsoleEvents(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return {
    ...state,
    browser: {
      ...state.browser,
      consoleEvents: [],
    },
  };
}

export function clearBrowserNetworkEvents(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return {
    ...state,
    browser: {
      ...state.browser,
      networkEvents: [],
    },
  };
}

export function applyInteractionAndBrowserEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent | VoiceEvent | InteractionEvent | BrowserDaemonEvent,
): FeroWorkbenchState | null {
  if (event.type === "interaction_state_changed") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        enabled: event.enabled,
        mode: event.mode,
        state: event.state,
        confirmRequired:
          event.state === "awaiting_confirm"
            ? state.interaction.confirmRequired
            : null,
        emergencyReason:
          event.state === "paused_by_user"
            ? state.interaction.emergencyReason
            : null,
        ...(event.enabled && event.mode !== "off"
          ? {}
          : { cursors: {}, annotations: {} }),
      },
    };
  }
  if (event.type === "interaction_cursor_update") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        cursors: {
          ...state.interaction.cursors,
          [event.agent_id]: {
            agent_id: event.agent_id,
            agent_label: event.display_name || event.agent_label,
            accent_color: event.color_hex || event.accent_color || "#3b82f6",
            x: event.x,
            y: event.y,
            clicking: event.clicking,
            state: event.state,
            updated_at_ms: Date.now(),
          },
        },
      },
    };
  }
  if (event.type === "interaction_annotation_upsert") {
    const ttl = event.ttl_ms > 0 ? event.ttl_ms : 4000;
    return {
      ...state,
      interaction: {
        ...state.interaction,
        annotations: {
          ...state.interaction.annotations,
          [event.id]: {
            id: event.id,
            agent_id: event.agent_id,
            kind: event.kind,
            rect: event.rect,
            label: event.label || event.display_name,
            accent_color: event.color_hex || event.accent_color || "#3b82f6",
            expires_at_ms: Date.now() + ttl,
          },
        },
      },
    };
  }
  if (event.type === "interaction_annotation_clear") {
    if (!event.agent_id) {
      return {
        ...state,
        interaction: {
          ...state.interaction,
          annotations: {},
        },
      };
    }
    const nextAnnotations: Record<string, InteractionAnnotationEntry> = {};
    for (const [id, item] of Object.entries(state.interaction.annotations)) {
      if (item.agent_id !== event.agent_id) {
        nextAnnotations[id] = item;
      }
    }
    return {
      ...state,
      interaction: {
        ...state.interaction,
        annotations: nextAnnotations,
      },
    };
  }
  if (event.type === "interaction_lease_changed") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        holderAgentId: event.holder_agent_id ?? null,
        queuedAgents: event.queued_agents ?? [],
      },
    };
  }
  if (event.type === "interaction_roster_updated") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        roster: event.agents ?? [],
      },
    };
  }
  if (event.type === "interaction_confirm_required") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        state: "awaiting_confirm",
        confirmRequired: {
          action_id: event.action_id,
          agent_id: event.agent_id,
          summary: event.summary,
          countdown_secs: Math.max(1, event.countdown_secs || 3),
          received_at_ms: Date.now(),
        },
      },
    };
  }
  if (event.type === "interaction_emergency_takeover") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        state: "paused_by_user",
        emergencyReason: event.reason,
        confirmRequired: null,
      },
    };
  }
  if (event.type === "browser_state_changed") {
    const becameActive = !state.browser.active && event.active;
    return {
      ...state,
      ...(becameActive
        ? { rightDrawerOpen: true, rightDrawerTab: "browser" as const }
        : {}),
      browser: {
        ...state.browser,
        active: event.active,
        url: event.url,
        title: event.title,
        pausedByUser: event.paused_by_user,
        headless: event.headless,
        consoleErrorCount: event.console_error_count,
        networkErrorCount: event.network_error_count,
        frame: event.active ? state.browser.frame : null,
      },
    };
  }

  if (event.type === "browser_frame") {
    return {
      ...state,
      browser: {
        ...state.browser,
        active: true,
        url: event.url || state.browser.url,
        title: event.title || state.browser.title,
        viewportWidth: event.width > 0 ? event.width : state.browser.viewportWidth,
        viewportHeight: event.height > 0 ? event.height : state.browser.viewportHeight,
        frame: {
          jpeg_base64: event.jpeg_base64,
          url: event.url,
          title: event.title,
          width: event.width,
          height: event.height,
          cursor_x: event.cursor_x,
          cursor_y: event.cursor_y,
          action_label: event.action_label,
        },
      },
    };
  }

  if (event.type === "browser_console_event") {
    const nextEvents = [
      ...state.browser.consoleEvents,
      {
        id: nextEntryId("bcon"),
        level: event.level,
        text: event.text,
        source: event.source,
        timestamp_ms: event.timestamp_ms,
      },
    ];
    const bounded =
      nextEvents.length > MAX_BROWSER_CONSOLE_EVENTS
        ? nextEvents.slice(nextEvents.length - MAX_BROWSER_CONSOLE_EVENTS)
        : nextEvents;
    return {
      ...state,
      browser: {
        ...state.browser,
        consoleEvents: bounded,
      },
    };
  }

  if (event.type === "browser_network_event") {
    const nextEvents = [
      ...state.browser.networkEvents,
      {
        id: nextEntryId("bnet"),
        method: event.method,
        url: event.url,
        status: event.status,
        failed: event.failed,
        error_text: event.error_text,
        timestamp_ms: event.timestamp_ms,
      },
    ];
    const bounded =
      nextEvents.length > MAX_BROWSER_NETWORK_EVENTS
        ? nextEvents.slice(nextEvents.length - MAX_BROWSER_NETWORK_EVENTS)
        : nextEvents;
    return {
      ...state,
      browser: {
        ...state.browser,
        networkEvents: bounded,
      },
    };
  }

  return null;
}
