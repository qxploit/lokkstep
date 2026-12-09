/* @refresh reload */
// Entry point: mounts the root SolidJS component into <div id="root">.
import { render } from 'solid-js/web'
import '@fontsource/ibm-plex-sans/400.css'
import '@fontsource/ibm-plex-sans/500.css'
import '@fontsource/ibm-plex-sans/600.css'
import '@fontsource/ibm-plex-sans/700.css'
import '@fontsource/ibm-plex-mono/400.css'
import '@fontsource/ibm-plex-mono/500.css'
import './index.css'
import App from './App'

// index.html must contain <div id="root">; fail loudly if it was removed
// rather than rendering nothing.
const root = document.getElementById('root')
if (!root) {
  throw new Error('Missing <div id="root"> in index.html')
}

render(() => <App />, root)
