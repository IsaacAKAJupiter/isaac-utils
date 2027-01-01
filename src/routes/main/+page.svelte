<script lang="ts">
    import { window } from '@tauri-apps/api';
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
    import { configShortcutLastChange, configStore } from '../../stores/config';
    import { isMinimized } from '../../stores/main-window';
    import { tools } from '../../tools';
    import { getConfig } from '../../util/config';
    import { checkForAppUpdates } from '../../util/tauri';
    import { handleP2PReceiveMessage } from '../../util/ws';

    let page = $state<string>(tools[0].id);
    let tool = $derived(tools.find((t) => t.id === page));
    let onResizeUnlisten: UnlistenFn;
    let updateCheckUnlisten: UnlistenFn;
    let p2pUnlisten: UnlistenFn;
    let configShortcutChangeUnsubscriber: Unsubscriber;

    async function registerShortcuts() {
        if (!$configStore) return;

        for (const shortcut of tools.flatMap((t) => t.shortcuts ?? [])) {
            const keys = $configStore.shortcuts[shortcut.key];
            if (await isRegistered(keys)) continue;

            await register(keys, (event) => {
                if (event.state === 'Released' && $configStore) {
                    shortcut.run($configStore);
                }
            });
        }
    }

    async function reregisterShortcuts() {
        // Unregister, register.
        await unregisterAll();
        await registerShortcuts();
    }

    onMount(async () => {
        await getConfig();
        await registerShortcuts();

        // Listen for shortcut changes.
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
    });

    onDestroy(() => {
        onResizeUnlisten?.();
        updateCheckUnlisten?.();
        p2pUnlisten?.();
        configShortcutChangeUnsubscriber?.();
    });
</script>

<Alerts />

<div class="flex">
    <Sidenav onPageChange={(p) => (page = p)} />

    <main class="flex-1">
        {#if page == 'settings'}
            <SettingsBase />
        {:else if tool}
            <tool.component />
        {/if}
    </main>
</div>
