'use client'

// KeystoneField: the animated 3D backdrop of the Lokkstep website.
//
// A grid of points laid out on a plane is projected in perspective and lifted
// by a few travelling waves, so it reads as a calm, living terrain behind the
// hero. Points near wave crests glow in the brand amber. The camera leans
// gently toward the pointer (parallax).
//
// Why raw WebGL2 and no 3D library: the effect only needs one draw call of a
// few thousand points, so a ~150 line component keeps the site light (no
// extra dependency to download) and fully under our control.
//
// Behaviour that keeps it polite:
// - pauses when off screen (IntersectionObserver) or when the tab is hidden;
// - renders a single still frame when the user prefers reduced motion;
// - caps the device pixel ratio at 2 to protect laptops and phones;
// - renders nothing (the CSS background stays) if WebGL2 is unavailable.

import { useEffect, useRef } from 'react'

/** Number of points along each side of the grid. 120 x 120 = 14,400 points. */
const GRID_SIZE = 120

const VERTEX_SHADER = `#version 300 es
precision highp float;

in vec2 aGrid;              // grid position in [-1, 1] x [-1, 1]
uniform float uTime;        // seconds since start
uniform vec2 uPointer;      // pointer in [-1, 1], used for parallax
uniform float uAspect;      // canvas width / height
uniform float uPixelRatio;  // device pixel ratio, scales point size
out float vCrest;           // 0..1, how close the point is to a wave crest
out float vFade;            // 0..1, fades points toward the horizon

// Sum of a few travelling waves: cheap, smooth and never repeating visibly.
float terrain(vec2 p, float t) {
  float h = 0.0;
  h += sin(p.x * 3.1 + t * 0.55) * 0.12;
  h += sin(p.y * 4.3 - t * 0.42) * 0.09;
  h += sin((p.x + p.y) * 6.7 + t * 0.9) * 0.035;
  h += sin(length(p - vec2(0.35, -0.2)) * 9.0 - t * 1.1) * 0.05;
  return h;
}

void main() {
  float t = uTime;
  vec2 p = aGrid;
  float height = terrain(p, t);

  // World position: the grid lies on the XZ plane, height goes up (Y).
  vec3 world = vec3(p.x * 1.6, height, p.y * 1.6);

  // Camera: tilted down over the terrain, nudged by the pointer.
  float yaw = uPointer.x * 0.18;
  float pitch = 0.55 + uPointer.y * 0.08;
  mat3 rotY = mat3(cos(yaw), 0.0, -sin(yaw), 0.0, 1.0, 0.0, sin(yaw), 0.0, cos(yaw));
  mat3 rotX = mat3(1.0, 0.0, 0.0, 0.0, cos(pitch), sin(pitch), 0.0, -sin(pitch), cos(pitch));
  vec3 view = rotX * (rotY * world) + vec3(0.0, -0.42, 2.1);

  // Perspective projection.
  float fov = 1.25;
  gl_Position = vec4(view.x * fov / uAspect, view.y * fov, view.z * 0.1, view.z);

  // Nearer points are bigger; crests glow.
  gl_PointSize = (5.5 / view.z) * uPixelRatio;
  vCrest = smoothstep(0.08, 0.22, height);
  vFade = clamp(1.9 - view.z * 0.5, 0.0, 1.0);
}
`

const FRAGMENT_SHADER = `#version 300 es
precision highp float;

in float vCrest;
in float vFade;
uniform vec3 uBase;    // resting point colour
uniform vec3 uGlow;    // crest colour (brand amber)
out vec4 outColor;

void main() {
  // Round, soft-edged points instead of squares.
  vec2 c = gl_PointCoord - 0.5;
  float d = dot(c, c);
  if (d > 0.25) discard;
  float edge = smoothstep(0.25, 0.05, d);
  vec3 color = mix(uBase, uGlow, vCrest);
  float alpha = edge * vFade * mix(0.55, 1.0, vCrest);
  outColor = vec4(color * alpha, alpha);
}
`

/** "#RRGGBB" -> [r, g, b] in 0..1, for shader uniforms. */
function hexToRgb(hex: string): [number, number, number] {
  const value = Number.parseInt(hex.replace('#', ''), 16)
  return [((value >> 16) & 255) / 255, ((value >> 8) & 255) / 255, (value & 255) / 255]
}

function compileShader(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader | null {
  const shader = gl.createShader(type)
  if (!shader) return null
  gl.shaderSource(shader, source)
  gl.compileShader(shader)
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    // A shader error is a programming mistake: surface it in development.
    console.error('KeystoneField shader error:', gl.getShaderInfoLog(shader))
    gl.deleteShader(shader)
    return null
  }
  return shader
}

type KeystoneFieldProps = {
  /** Extra classes for the wrapping element (size and position come from the parent). */
  className?: string
  /** Resting point colour. Defaults to the Keystone dark neutral. */
  baseColor?: string
  /** Crest colour. Defaults to the Keystone amber. */
  glowColor?: string
}

export function KeystoneField({ className, baseColor = '#928579', glowColor = '#FFC06A' }: KeystoneFieldProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const gl = canvas.getContext('webgl2', { antialias: true, premultipliedAlpha: true, alpha: true })
    if (!gl) return // No WebGL2: the CSS background behind the canvas stays visible.

    const vertex = compileShader(gl, gl.VERTEX_SHADER, VERTEX_SHADER)
    const fragment = compileShader(gl, gl.FRAGMENT_SHADER, FRAGMENT_SHADER)
    if (!vertex || !fragment) return
    const program = gl.createProgram()
    gl.attachShader(program, vertex)
    gl.attachShader(program, fragment)
    gl.linkProgram(program)
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return
    gl.useProgram(program)

    // Grid points in [-1, 1] x [-1, 1].
    const points = new Float32Array(GRID_SIZE * GRID_SIZE * 2)
    for (let row = 0; row < GRID_SIZE; row++) {
      for (let col = 0; col < GRID_SIZE; col++) {
        const index = (row * GRID_SIZE + col) * 2
        points[index] = (col / (GRID_SIZE - 1)) * 2 - 1
        points[index + 1] = (row / (GRID_SIZE - 1)) * 2 - 1
      }
    }
    const buffer = gl.createBuffer()
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.bufferData(gl.ARRAY_BUFFER, points, gl.STATIC_DRAW)
    const gridLocation = gl.getAttribLocation(program, 'aGrid')
    gl.enableVertexAttribArray(gridLocation)
    gl.vertexAttribPointer(gridLocation, 2, gl.FLOAT, false, 0, 0)

    const uniforms = {
      time: gl.getUniformLocation(program, 'uTime'),
      pointer: gl.getUniformLocation(program, 'uPointer'),
      aspect: gl.getUniformLocation(program, 'uAspect'),
      pixelRatio: gl.getUniformLocation(program, 'uPixelRatio'),
      base: gl.getUniformLocation(program, 'uBase'),
      glow: gl.getUniformLocation(program, 'uGlow'),
    }
    gl.uniform3fv(uniforms.base, hexToRgb(baseColor))
    gl.uniform3fv(uniforms.glow, hexToRgb(glowColor))
    gl.enable(gl.BLEND)
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA)

    // Pointer parallax, eased so the camera drifts instead of snapping.
    const pointerTarget = { x: 0, y: 0 }
    const pointer = { x: 0, y: 0 }
    const onPointerMove = (event: PointerEvent) => {
      pointerTarget.x = (event.clientX / window.innerWidth) * 2 - 1
      pointerTarget.y = (event.clientY / window.innerHeight) * 2 - 1
    }
    window.addEventListener('pointermove', onPointerMove, { passive: true })

    // Match the drawing buffer to the displayed size (pixel ratio capped at 2).
    const pixelRatio = Math.min(window.devicePixelRatio || 1, 2)
    const resize = () => {
      const width = Math.max(1, Math.floor(canvas.clientWidth * pixelRatio))
      const height = Math.max(1, Math.floor(canvas.clientHeight * pixelRatio))
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width
        canvas.height = height
      }
      gl.viewport(0, 0, width, height)
      gl.uniform1f(uniforms.aspect, width / height)
      gl.uniform1f(uniforms.pixelRatio, pixelRatio)
    }
    const resizeObserver = new ResizeObserver(resize)
    resizeObserver.observe(canvas)
    resize()

    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    const start = performance.now()
    let frame = 0
    let visible = true

    const draw = (now: number) => {
      pointer.x += (pointerTarget.x - pointer.x) * 0.04
      pointer.y += (pointerTarget.y - pointer.y) * 0.04
      gl.uniform1f(uniforms.time, reducedMotion ? 6 : (now - start) / 1000)
      gl.uniform2f(uniforms.pointer, pointer.x, pointer.y)
      gl.clearColor(0, 0, 0, 0)
      gl.clear(gl.COLOR_BUFFER_BIT)
      gl.drawArrays(gl.POINTS, 0, GRID_SIZE * GRID_SIZE)
    }
    const loop = (now: number) => {
      draw(now)
      if (visible && !document.hidden) frame = requestAnimationFrame(loop)
    }
    const startLoop = () => {
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(loop)
    }

    // Reduced motion: one still frame, no loop.
    if (reducedMotion) {
      draw(performance.now())
    } else {
      startLoop()
    }

    // Pause when off screen or when the tab is hidden.
    const intersectionObserver = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting
      if (visible && !reducedMotion) startLoop()
    })
    intersectionObserver.observe(canvas)
    const onVisibilityChange = () => {
      if (!document.hidden && visible && !reducedMotion) startLoop()
    }
    document.addEventListener('visibilitychange', onVisibilityChange)

    return () => {
      cancelAnimationFrame(frame)
      window.removeEventListener('pointermove', onPointerMove)
      document.removeEventListener('visibilitychange', onVisibilityChange)
      resizeObserver.disconnect()
      intersectionObserver.disconnect()
      gl.deleteBuffer(buffer)
      gl.deleteProgram(program)
      gl.deleteShader(vertex)
      gl.deleteShader(fragment)
    }
  }, [baseColor, glowColor])

  // Decorative only: hidden from assistive technology.
  return <canvas ref={canvasRef} aria-hidden="true" className={className} style={{ width: '100%', height: '100%', display: 'block' }} />
}
