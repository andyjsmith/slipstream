#version 140

uniform sampler2D sampler;
in vec2 texcoord0;

out vec4 fragColor;

void main(void)
{
    vec4 result;
    result = texture(sampler, texcoord0);
    fragColor = result;
}
