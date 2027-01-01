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
    /** Empty if the desktop lets the user pick. */
    monitors: CastMonitor[];
    desktop: {
        /** Its dialog is open. */
        picking: boolean;
        /** It uses the same screen next time, without asking. */
        remembers: boolean;
    } | null;
    /** What can make the video. Processor means although there is a graphics card. */
    encoder: 'checking' | 'fine' | 'processor' | 'missing';
}

type CastEvent =
    | { event: 'state'; state: CastState }
    | { event: 'thumbnails'; images: Record<string, string> }
    | { event: 'open' };

export type CastCommand =
    | { do: 'state' | 'stop' | 'thumbnails' | 'identify' | 'pickScreen' }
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

/** Null until casting is ready. */
export const castState = writable<CastState | null>(null);
/** Pictures of the monitors, by name. */
export const castThumbnails = writable<Record<string, string>>({});
/** Why casting isn't ready. */
export const castProblem = writable<string | null>(null);

export const isCasting = derived(
    castState,
    (state) => !!state && state.phase !== 'off'
);

export async function startCast() {
    castProblem.set(null);
    try {
        await invoke('c_cast_start');
        await sendCast({ do: 'state' });
    } catch (e) {
        castProblem.set(`${e}`);
    }
}

/** Ends casting for an update, after telling the receiver. */
export async function quitCast() {
    await invoke('c_cast_quit');
    castState.set(null);
    castThumbnails.set({});
    castProblem.set('Casting was stopped for the update.');
}

export async function sendCast(message: CastCommand) {
    await invoke('c_cast_send', { message });
}

/** Listens to what casting reports, and carries on with sound that was on when the app closed. */
export async function initCast() {
    const unlisten = await listen<CastEvent>('e_cast', ({ payload }) =>
        handleCastEvent(payload)
    );
    if (await invoke<boolean>('c_cast_should_resume')) await startCast();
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
            castThumbnails.set(event.images);
            break;
        case 'open': {
            // Someone started the separate app, which leaves it to this one.
            currentPage.set('cast');
            const window = getCurrentWindow();
            await window.show();
            await window.setFocus();
            break;
        }
    }
}

/** The page shows the message too, so only notify when it isn't on screen. */
async function notifyIfAway(message: string) {
    const visible = await getCurrentWindow().isVisible();
    if (!visible || get(currentPage) !== 'cast') {
        sendNotification({ title: 'Casting Ended', body: message });
    }
}
