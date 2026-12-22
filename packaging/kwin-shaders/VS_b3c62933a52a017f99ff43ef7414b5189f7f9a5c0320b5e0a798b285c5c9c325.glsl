#version 140

in vec4 position;

out vec2 position0;

uniform mat4 modelViewProjectionMatrix;

void main()
{
    position0 = position.xy;
    gl_Position = modelViewProjectionMatrix * position;
}

