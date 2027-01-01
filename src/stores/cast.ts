import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { derived, get, writable } from 'svelte/store';
import { sendNotification } from '../util/notification';
import { currentPage } from './main-window';

export interface CastQuality {
    longSide: number;
    fps: number;
}

export interface CastMonitor {
    name: string;
    number: number;
    main: boolean;
    left: number;
    top: number;
    width: number;
    height: number;
}

export interface CastReceiver {
    id: string;
    name: string;
    address: string;
    /** Found on the network just now. */
    here: boolean;
    paired: boolean;
}

export interface CastState {
    phase: 'off' | 'connecting' | 'waiting' | 'casting';
    on: string;
    castingPicture: boolean;
    sending: string;
    reduced: boolean;
    /** Why the last cast ended. */
    message: string;
    pin: { receiver: string; wrong: boolean } | null;
    /** Whether the user last picked screen and sound, or only sound. */
    picture: boolean;
    paused: boolean;
    sound: boolean;
    monitor: string;
    quality: CastQuality;
    receivers: CastReceiver[];
    monitors: CastMonitor[];
}

type CastEvent =
    | { event: 'state'; state: CastState }
    | { event: 'thumbnails'; images?: Record<string, string> }
    | { event: 'busy' | 'open' | 'ended' };

export type CastCommand =
    | { do: 'state' | 'stop' | 'thumbnails' | 'identify' }
    | {
          do: 'start';
          id: string;
          name: string;
          address: string;
          picture: boolean;
      }
    | { do: 'pin'; pin: string }
    | { do: 'picture'; picture: boolean }
    | ({ do: 'choose' } & Partial<
          Pick<CastState, 'paused' | 'sound' | 'monitor'> & CastQuality
      >);

/** Null until the casting program has started. */
export const castState = writable<CastState | null>(null);
/** Pictures of the monitors, by name. */
export const castThumbnails = writable<Record<string, string>>({});
/** Why the casting program isn't running. */
export const castProblem = writable<string | null>(null);

export const isCasting = derived(
    castState,
    (state) => !!state && state.phase !== 'off'
);

export async function startCastProgram() {
    castProblem.set(null);
    try {
        await invoke('c_cast_start');
        await sendCast({ do: 'state' });
    } catch (e) {
        // If it ended by itself, it may have said why already.
        castProblem.update((p) => p ?? `Casting could not start: ${e}`);
    }
}

export async function sendCast(message: CastCommand) {
    await invoke('c_cast_send', { message });
}

/** Listens to the casting program, and carries on with sound that was on when the app closed. */
export async function initCast() {
    const unlisten = await listen<CastEvent>('e_cast', ({ payload }) =>
        handleCastEvent(payload)
    );
    if (await invoke<boolean>('c_cast_should_resume')) await startCastProgram();
    return unlisten;
}

async function handleCastEvent(event: CastEvent) {
    switch (event.event) {
        case 'state': {
            const before = get(castState);
            castState.set(event.state);
            if (event.state.message && event.state.message !== before?.message) {
                await notifyIfAway(event.state.message);
            }
            break;
        }
        case 'thumbnails':
            castThumbnails.set(event.images ?? {});
            break;
        case 'busy':
            castProblem.set(
                "Isaac's Simple Screencast is already running on its own. Right-click its icon near the clock and quit it, then try again."
            );
            break;
        case 'open': {
            // Someone started the separate app, which leaves it to this one.
            currentPage.set('cast');
            const window = getCurrentWindow();
            await window.show();
            await window.setFocus();
            break;
        }
        case 'ended':
            castState.set(null);
            castThumbnails.set({});
            castProblem.update((p) => p ?? 'Casting has stopped running.');
            break;
    }
}

/** The page shows the message too, so only notify when it isn't on screen. */
async function notifyIfAway(message: string) {
    const visible = await getCurrentWindow().isVisible();
    if (!visible || get(currentPage) !== 'cast') {
        sendNotification({ title: 'Casting Ended', body: message });
    }
}
