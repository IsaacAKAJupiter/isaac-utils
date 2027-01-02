<script lang="ts">
    import { window } from '@tauri-apps/api';
    import { invoke } from '@tauri-apps/api/core';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import {
        isRegistered,
        register,
        unregisterAll,
    } from '@tauri-apps/plugin-global-shortcut';
    import { onDestroy, onMount } from 'svelte';
    import type { Unsubscriber } from 'svelte/store';
    import Alerts from '../../components/alerts/alerts.svelte';
    import SettingsBase from '../../components/settings/base.svelte';
    import Sidenav from '../../components/sidenav.svelte';
    import { addAlert } from '../../stores/alert';
    import { initCast } from '../../stores/cast';
    import { configShortcutLastChange, configStore } from '../../stores/config';
    import { initLink } from '../../stores/link';
    import { currentPage, isMinimized } from '../../stores/main-window';
    import { actions, tools, trayActions } from '../../tools';
    import { getConfig } from '../../util/config';
    import { sendNotification } from '../../util/notification';
    import { canCast } from '../../util/platform';
    import { checkForAppUpdates } from '../../util/tauri';
    import { handleP2PReceiveMessage } from '../../util/ws';

    let tool = $derived(tools.find((t) => t.id === $currentPage));
    let onResizeUnlisten: UnlistenFn;
    let updateCheckUnlisten: UnlistenFn;
    let p2pUnlisten: UnlistenFn;
    let actionUnlisten: UnlistenFn;
    let castUnlisten: UnlistenFn;
    let linkUnlisten: UnlistenFn;
    let trayActionsUnsubscriber: Unsubscriber;
    let configShortcutChangeUnsubscriber: Unsubscriber;

    async function registerShortcuts() {
        if (!$configStore) return;

        for (const action of actions) {
            if (!action.shortcut) continue;

            const keys = $configStore.shortcuts[action.shortcut];
            try {
                if (await isRegistered(keys)) continue;

                await register(keys, (event) => {
                    if (event.state === 'Released') runAction(action.id);
                });
            } catch (e) {
                // Another app may have it, and Wayland has no support for them.
                console.error(e);
                addAlert({
                    type: 'error',
                    message: `Could not register the shortcut ${keys}.`,
                    timeout: 7500,
                });
            }
        }
    }

    function runAction(id: string) {
        if (!$configStore) return;

        const action = actions.find((a) => a.id === id);
        if (!action) {
            sendNotification({
                title: 'Unknown Action',
                body: `There is no action called ${id}.`,
            });
            return;
        }

        action.run($configStore);
    }

    async function runRequestedActions() {
        for (const id of await invoke<string[]>('c_take_actions')) {
            runAction(id);
        }
    }

    async function reregisterShortcuts() {
        // Unregister, register.
        await unregisterAll();
        await registerShortcuts();
    }

    onMount(async () => {
        await getConfig();

        // Register shortcuts, now and whenever they change.
        configShortcutChangeUnsubscriber =
            configShortcutLastChange.subscribe(reregisterShortcuts);

        // Listen to resize change to get minimized boolean.
        const currentWindow = window.getCurrentWindow();
        isMinimized.set(await currentWindow.isMinimized());
        onResizeUnlisten = await currentWindow.onResized(async () => {
            isMinimized.set(await currentWindow.isMinimized());
        });

        // Listen for update check.
        checkForAppUpdates(false);
        updateCheckUnlisten = await listen('e_check_for_update', () => {
            checkForAppUpdates(true);
        });

        // Listen for p2p event.
        p2pUnlisten = await listen<{ event: string; data: any }>(
            'e_p2p',
            (event) => {
                handleP2PReceiveMessage(event.payload);
            }
        );

        // Show the actions in the tray menu, and run the ones asked for from there or the command line.
        trayActionsUnsubscriber = trayActions.subscribe((shown) => {
            invoke('c_set_tray_actions', {
                actions: shown.map(({ id, name }) => ({ id, name })),
            });
        });
        actionUnlisten = await listen('e_action', runRequestedActions);
        await runRequestedActions();

        linkUnlisten = await initLink();
        if (canCast) castUnlisten = await initCast();
    });

    onDestroy(() => {
        onResizeUnlisten?.();
        updateCheckUnlisten?.();
        p2pUnlisten?.();
        actionUnlisten?.();
        castUnlisten?.();
        linkUnlisten?.();
        trayActionsUnsubscriber?.();
        configShortcutChangeUnsubscriber?.();
    });
</script>

<Alerts />

<div class="flex">
    <Sidenav onPageChange={(p) => ($currentPage = p)} />

    <main class="flex-1">
        {#if $currentPage == 'settings'}
            <SettingsBase />
        {:else if tool}
            <tool.component />
        {/if}
    </main>
</div>
