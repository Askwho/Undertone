import "@fontsource-variable/figtree";
import "@fontsource-variable/newsreader/opsz.css";
import "./lib/theme.css";
import { mount } from "svelte";
import App from "./App.svelte";
import { api } from "./lib/api";
import { decks, engine, now, player } from "./lib/engine.svelte";
import { go, ui } from "./lib/store.svelte";

// A handle for poking at the player from a debugger (see README, "Debugging").
(window as unknown as Record<string, unknown>).undertone = { engine, player, now, decks, ui, api, go };

export default mount(App, { target: document.getElementById("app")! });
