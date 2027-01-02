<script lang="ts">
    import { invoke } from '@tauri-apps/api/core';
    import { addAlert } from '../../stores/alert';
    import { configShortcutLastChange, configStore } from '../../stores/config';
    import { getConfigCopy, writeConfig, type Config } from '../../util/config';

    let { name }: { name: keyof Config['shortcuts'] } = $props();

    let changing = $state(false);
    let saving = false;

    async function handleKeyEvent(event: KeyboardEvent) {
        event.stopPropagation();
        event.preventDefault();

        // If key not valid.
        if (['Control', 'Shift', 'Alt', 'Meta'].includes(event.key)) return;

        const keys: string[] = [];
        if (event.ctrlKey) keys.push('Ctrl');
        if (event.metaKey) keys.push('Cmd');
        if (event.altKey) keys.push('Alt');
        if (event.shiftKey) keys.push('Shift');
        keys.push(event.code);

        // Only update the shortcut if an actual key was pressed alongside modifiers.
        const shortcut = keys.join('+');

        const valid = await invoke<boolean>('c_valid_shortcut', {
            shortcut,
        });
        if (!valid) {
            addAlert({
                type: 'error',
                message: `Invalid key (${event.code}) pressed. See https://github.com/tauri-apps/global-hotkey/blob/dev/src/hotkey.rs#L238 for all possible keys.`,
                timeout: 7500,
            });
            return;
        }

        save(shortcut);
    }

    async function save(shortcut: string) {
        if (!$configStore || saving) return;

        saving = true;

        // Update config.
        const newConfig = getConfigCopy($configStore);
        newConfig.shortcuts[name] = shortcut;
        configStore.set(newConfig);
        await writeConfig(newConfig);

        // Make sure to update the store for the updated shortcuts.
        configShortcutLastChange.set(Date.now());

        addAlert({
            type: 'success',
            message: 'Saved shortcut!',
            timeout: 5000,
        });

        saving = false;
        changing = false;
    }
</script>

<svelte:window onkeydown={(e) => changing && handleKeyEvent(e)} />

<div class="flex space-x-2 items-center">
    <p class="text-sm">
        {changing
            ? 'Waiting for shortcut...'
            : $configStore?.shortcuts[name] || 'None'}
    </p>
    {#if !changing}
        <button class="main-btn" onclick={() => (changing = true)}>
            Update
        </button>
    {:else}
        <button class="red-btn" onclick={() => (changing = false)}>
            Cancel
        </button>
    {/if}
</div>
