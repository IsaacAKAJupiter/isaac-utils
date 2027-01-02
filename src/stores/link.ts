import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { get, writable } from 'svelte/store';
import { formatBytes } from '../util/format';
import { sendNotification } from '../util/notification';
import { addAlert } from './alert';
import { currentPage } from './main-window';

export interface LinkDevice {
    id: string;
    name: string;
    address: string;
    /** Found on the network just now. */
    here: boolean;
    paired: boolean;
    /** Its files arrive without asking. */
    alwaysAccept: boolean;
    /** Can be asked for a picture. */
    camera: boolean;
}

export type LinkPairing = { name: string } & (
    | { step: 'connecting' }
    /** The user has to type the PIN that the other device shows. */
    | { step: 'typing'; wrong: boolean }
    /** The user has to type this on the other device. */
    | { step: 'showing'; pin: string }
);

export interface LinkState {
    /** What others see this computer as. */
    name: string;
    addresses: string[];
    visible: boolean;
    /** Why others can't find or reach this computer. */
    problem: string;
    devices: LinkDevice[];
    pairing: LinkPairing | null;
    /** Why the last pairing failed. */
    message: string;
    /** Where received files go. */
    folder: string;
}

/** Something sent or received. */
export type LinkItem = {
    id: string;
    device: string;
    name: string;
    incoming: boolean;
    /** Milliseconds since 1970. */
    at: number;
} & (LinkText | LinkFiles) &
    (
        | {
              /** Asking is when this user has to accept it, and waiting when the other one has to. */
              status:
                  | 'starting'
                  | 'waiting'
                  | 'asking'
                  | 'moving'
                  /** It carries on once the other device is back. */
                  | 'paused'
                  | 'done'
                  | 'cancelled';
          }
        | { status: 'failed'; reason: string }
    );

interface LinkText {
    kind: 'text';
    text: string;
}

export interface LinkFiles {
    kind: 'files';
    /** Of the first few files and folders that were chosen. */
    names: string[];
    /** How many were chosen. */
    chosen: number;
    /** Including those in folders. */
    files: number;
    size: number;
    done: number;
    /** Where the first one is, once it's received. */
    saved: string | null;
    /** It's one picture, which went to the clipboard. */
    picture: boolean;
}

type LinkEvent =
    | { event: 'state'; state: LinkState }
    | { event: 'items'; items: LinkItem[] }
    | { event: 'item'; item: LinkItem }
    | { event: 'progress'; id: string; done: number }
    | { event: 'askedPicture'; name: string; problem: string | null }
    | { event: 'paired'; id: string };

export type LinkCommand =
    | { do: 'state' | 'cancelPairing' }
    | { do: 'look' | 'visible'; on: boolean }
    | { do: 'pair'; id: string; name: string; address: string }
    | { do: 'pin'; pin: string }
    | {
          do: 'forget' | 'removeItem' | 'accept' | 'cancel' | 'again';
          id: string;
      }
    | { do: 'sendText'; to: string; text: string }
    | { do: 'askPicture'; to: string }
    | { do: 'sendFiles'; to: string; paths: string[] }
    | { do: 'alwaysAccept'; id: string; on: boolean }
    /** Null means the usual folder. */
    | { do: 'folder'; path: string | null };

/** Null until it's ready. */
export const linkState = writable<LinkState | null>(null);
/** Oldest first. */
export const linkItems = writable<LinkItem[]>([]);
/** Why it isn't ready. */
export const linkProblem = writable<string | null>(null);
/** The ID of the device to send to. */
export const linkChosen = writable<string | null>(null);

export async function startLink() {
    linkProblem.set(null);
    try {
        await invoke('c_link_start');
        await sendLink({ do: 'state' });
    } catch (e) {
        linkProblem.set(`${e}`);
    }
}

export async function sendLink(message: LinkCommand) {
    await invoke('c_link_send', { message });
}

export async function initLink() {
    const unlisten = await listen<LinkEvent>('e_link', ({ payload }) =>
        handleLinkEvent(payload)
    );
    const unlistenPictures = await listen<{
        name: string;
        problem: string | null;
    }>('e_picture', ({ payload: { name, problem } }) =>
        sendNotification(
            problem
                ? {
                      title: `Picture from ${name}`,
                      body: 'It could not be copied by itself. Open Isaac Utils and press Copy.',
                  }
                : {
                      title: `Picture from ${name}`,
                      body: "It's on the clipboard.",
                  }
        )
    );
    await startLink();
    return () => {
        unlisten();
        unlistenPictures();
    };
}

async function handleLinkEvent(event: LinkEvent) {
    switch (event.event) {
        case 'state': {
            const before = get(linkState)?.pairing;
            linkState.set(event.state);
            const pairing = event.state.pairing;
            if (pairing?.step === 'showing' && before?.step !== 'showing') {
                await notifyIfAway(
                    `${pairing.name} Wants to Pair`,
                    `If that's you, type ${pairing.pin} there.`
                );
            }
            break;
        }
        case 'items':
            linkItems.set(event.items);
            break;
        case 'item': {
            const { item } = event;
            const before = get(linkItems).find((i) => i.id === item.id);
            linkItems.update((items) =>
                before
                    ? items.map((i) => (i.id === item.id ? item : i))
                    : [...items, item]
            );
            if (item.incoming && item.status !== before?.status) {
                await notifyAbout(item);
            }
            break;
        }
        case 'progress':
            linkItems.update((items) =>
                items.map((i) =>
                    i.id === event.id && i.kind === 'files'
                        ? { ...i, done: event.done }
                        : i
                )
            );
            break;
        case 'askedPicture':
            addAlert({
                type: event.problem ? 'error' : 'info',
                message:
                    event.problem ??
                    `Now tap the notification on ${event.name}. The picture goes to this computer's clipboard.`,
                timeout: 8000,
            });
            break;
        case 'paired':
            linkChosen.set(event.id);
            break;
    }
}

/** Such as "a.txt, b.txt and 3 more". */
export function describeFiles({ names, chosen }: LinkFiles) {
    const more = chosen - names.length;
    return names.join(', ') + (more > 0 ? ` and ${more} more` : '');
}

async function notifyAbout(item: LinkItem) {
    if (item.kind === 'text') {
        await notifyIfAway(`Text from ${item.name}`, item.text);
        return;
    }
    const files = describeFiles(item);
    if (item.status === 'asking') {
        await notifyIfAway(
            `${item.name} Wants to Send Files`,
            `${files} (${formatBytes(item.size, 1)}). Open Isaac Utils to accept.`
        );
    } else if (item.status === 'done' && !item.picture) {
        await notifyIfAway(`Files from ${item.name}`, files);
    } else if (item.status === 'failed') {
        await notifyIfAway(`Files from ${item.name} Failed`, item.reason);
    }
}

/** Only notify when the page isn't on screen, as it shows the same. */
async function notifyIfAway(title: string, body: string) {
    const visible = await getCurrentWindow().isVisible();
    if (visible && get(currentPage) === 'send') return;
    sendNotification({
        title,
        body: body.length > 200 ? `${body.slice(0, 200)}…` : body,
    });
}
