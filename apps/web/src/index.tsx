/* @refresh reload */
// Entry point: mounts the root SolidJS component into <div id="root">.
import { render } from 'solid-js/web'
import './index.css'
import App from './App'

render(() => <App />, document.getElementById('root')!)
