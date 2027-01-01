<script lang="ts">
    import { disable, enable, isEnabled } from '@tauri-apps/plugin-autostart';
    import { onMount } from 'svelte';
    import { addAlert } from '../../stores/alert';

    let startsWithComputer = $state(false);

    async function changeStart() {
        try {
            await (startsWithComputer ? enable() : disable());
        } catch (e) {
            addAlert({
                type: 'error',
                message: `Could not change it: ${e}`,
                timeout: 7500,
            });
        }
        startsWithComputer = await isEnabled();
    }

    onMount(async () => {
        startsWithComputer = await isEnabled();
    });
</script>

<main>
    <p class="mt-8 mb-2 text-center text-2xl">Settings</p>

    <div class="px-4">
        <div class="p-4 bg-accent">
            <label class="flex space-x-2 items-center">
                <input
                    class="checkbox"
                    type="checkbox"
                    bind:checked={startsWithComputer}
                    onchange={changeStart}
                />
                <span>Start when I sign in</span>
            </label>
            <p class="text-xs mt-1">
                It starts without opening this window. Use the tray icon to open
                it.
            </p>
        </div>
    </div>
</main>
