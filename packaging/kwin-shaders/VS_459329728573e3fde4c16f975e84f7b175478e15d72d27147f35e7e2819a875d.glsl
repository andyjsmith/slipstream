#version 140

in vec4 position;
in vec4 texcoord;

out vec2 texcoord0;

out vec2 position0;

uniform mat4 modelViewProjectionMatrix;

void main()
{
    texcoord0 = texcoord.st;
    position0 = position.xy;
    gl_Position = modelViewProjectionMatrix * position;
}

